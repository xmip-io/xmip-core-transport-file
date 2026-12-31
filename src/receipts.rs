//! One proof per Journey in the destination. Linking a complete proof under
//! the Journey's name elects one staged Stream, which the proof names;
//! renaming that Stream out is the handoff. The proof stays even when the
//! recipient immediately moves the target.
//!
//! Only files are linked and renamed, never a folder: Windows refuses to
//! rename a folder while any program reads a file in it, as a virus scanner
//! does with one just written (open problem 716).
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use codec::digest::{Sha256, sha256};
use file::synced;
use transport::Outgoing;
use transport::claim::{Claimant, sender_of};
use transport::error::{Result, classify, protocol_error};
use xcore::spent::on_sync;

const ROOT: &str = ".xmip-receipts";
/// The digest a proof begins with; the staged Stream's name follows.
const DIGEST: usize = 32;
/// A proof's most bytes: its digest and a file name.
const PROOF: u64 = 1024;
/// The length of a Journey's name: its key's SHA-256 in hexadecimal.
const KEY: usize = 64;

fn refused(error: &io::Error) -> transport::TransportError {
    classify("File delivery receipt", error)
}

/// The directory `path` is in, its names on disk.
fn sync(path: &Path) -> Result<()> {
    on_sync(|| synced::directory(path)).map_err(|error| refused(&error))
}

struct Writing {
    body: File,
    digest: Sha256,
}

impl Write for Writing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.body.write_all(bytes)?;
        self.digest.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.body.flush()
    }
}

fn identity(path: &Path) -> Result<Sha256> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.eq_ignore_ascii_case(ROOT))
        .ok_or_else(|| protocol_error("invalid receipt target"))?;
    let mut digest = Sha256::new();
    digest.update(name.as_bytes());
    digest.update(&[0]);
    Ok(digest)
}

/// What a proof decided: the digest of the target's name and the Stream,
/// and the name the elected Stream was staged under.
struct Decision {
    digest: [u8; DIGEST],
    body: String,
}

/// The decision at `proof`; `None` where none is made. One that is no proof
/// of its Journey fails: it is never taken for a delivery, nor replaced.
fn decision(proof: &Path) -> Result<Option<Decision>> {
    let invalid = || protocol_error("invalid File receipt");
    match fs::symlink_metadata(proof) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(refused(&error)),
        Ok(info) if !info.is_file() || info.len() > PROOF => return Err(invalid()),
        Ok(_) => {}
    }
    let mut held = Vec::new();
    File::open(proof)
        .and_then(|file| file.take(PROOF).read_to_end(&mut held))
        .map_err(|error| refused(&error))?;
    let (digest, body) = held.split_first_chunk().ok_or_else(invalid)?;
    let key = proof.file_name().and_then(|name| name.to_str());
    let body = std::str::from_utf8(body)
        .ok()
        .filter(|body| sender_of(body).is_some() && body.get(..KEY) == key)
        .ok_or_else(invalid)?;
    Ok(Some(Decision {
        digest: *digest,
        body: body.to_string(),
    }))
}

/// Where the Stream elected at `proof` was staged, its digest `expected`.
fn matching(proof: &Path, expected: &[u8; DIGEST]) -> Result<PathBuf> {
    match decision(proof)? {
        Some(made) if made.digest == *expected => Ok(proof.with_file_name(made.body)),
        Some(_) => Err(protocol_error("File receipt conflicts with this Journey")),
        None => Err(protocol_error("the File receipt is gone")),
    }
}

/// The Stream at `body` and its proof at `marker`, whole and on disk.
fn stage(
    body: &Path,
    marker: &Path,
    digest: Sha256,
    outgoing: &Outgoing<'_>,
) -> Result<[u8; DIGEST]> {
    let name = body
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| protocol_error("invalid receipt target"))?;
    let mut writing = Writing {
        body: File::create_new(body).map_err(|error| refused(&error))?,
        digest,
    };
    outgoing.write_to(&mut writing)?;
    let digest = writing.digest.finish();
    let mut proof = File::create_new(marker).map_err(|error| refused(&error))?;
    proof
        .write_all(&digest)
        .and_then(|()| proof.write_all(name.as_bytes()))
        .map_err(|error| refused(&error))?;
    // Neither waits for the other: no proof names the Stream before both are
    // on disk.
    on_sync(|| {
        std::thread::scope(|scope| {
            let proof = std::thread::Builder::new().spawn_scoped(scope, || proof.sync_all())?;
            let body = writing.body.sync_all();
            proof
                .join()
                .unwrap_or_else(|why| std::panic::resume_unwind(why))
                .and(body)
        })
    })
    .map_err(|error| refused(&error))?;
    // The Stream is on disk under its name before a proof can name it.
    sync(body)?;
    Ok(digest)
}

/// Where the one Stream of the Journey of `proof` is staged: this one, or
/// the one elected before it, which this one must equal.
fn elected(
    proof: &Path,
    claimant: &Claimant,
    digest: Sha256,
    outgoing: &Outgoing<'_>,
) -> Result<PathBuf> {
    if proof.try_exists().map_err(|error| refused(&error))? {
        let mut check = digest;
        outgoing.write_to(&mut check)?;
        outgoing.kept()?;
        return matching(proof, &check.finish());
    }
    let key = proof
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| protocol_error("invalid receipt target"))?;
    let staged = [claimant.sending(key), claimant.sending(key)];
    let [body, marker] = staged
        .each_ref()
        .map(|name| proof.with_file_name(name.name()));
    let result = stage(&body, &marker, digest, outgoing).and_then(|digest| {
        outgoing.kept()?;
        // A link is made only where the name is free, so one is elected.
        match fs::hard_link(&marker, proof) {
            Ok(()) => Ok(body.clone()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => matching(proof, &digest),
            Err(error) => Err(refused(&error)),
        }
    });
    for path in [&body, &marker] {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a stage the removal leaves is removed as the node starts again, and says \
                      nothing of the send"
        )]
        let _ = discard(path);
    }
    result
}

/// The staged file at `path` removed, unless its Journey's proof names it.
/// Where that cannot be told it stays, for it may be the only copy.
fn discard(path: &Path) -> Result<()> {
    let name = path.file_name().and_then(|name| name.to_str());
    let Some((name, key)) = name.and_then(|name| Some((name, name.get(..KEY)?))) else {
        return Ok(());
    };
    if decision(&path.with_file_name(key))?.is_some_and(|made| made.body == name) {
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(refused(&error)),
        _ => Ok(()),
    }
}

fn publish(proof: &Path, body: &Path, path: &Path, outgoing: &Outgoing<'_>) -> Result<()> {
    // The destination must durably contain the decision before exposing bytes.
    sync(proof)?;
    match fs::rename(body, path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // A concurrent sender or an earlier start moved it. Never take
            // an inaccessible stage or a missing proof as success.
            if body.try_exists().map_err(|error| refused(&error))? || !proof.is_file() {
                return Err(refused(&error));
            }
        }
        Err(error) => return Err(refused(&error)),
    }
    sync(path).and_then(|()| sync(body)).inspect_err(|_| {
        outgoing.report(transport::outgoing::Delivery::Unconfirmed);
    })
}

/// The receipts of one Send Location, whose files all go to one directory.
#[derive(Debug, Default)]
pub(super) struct Receipts {
    /// Whether the receipt directory was put on disk here: once is enough
    /// for as long as it stands.
    rooted: AtomicBool,
}

impl Receipts {
    pub(super) fn send(
        &self,
        path: &Path,
        claimant: &Claimant,
        outgoing: &Outgoing<'_>,
    ) -> Result<()> {
        let key = outgoing
            .key()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| protocol_error("File receipts require a Journey key"))?;
        let digest = identity(path)?;
        let root = path.with_file_name(ROOT);
        self.root(&root)?;
        let proof = root.join(codec::hex::encode(&sha256(key.as_bytes())));
        let body = elected(&proof, claimant, digest, outgoing)?;
        publish(&proof, &body, path, outgoing)
    }

    /// The receipt directory at `root`, there and on disk: made again where
    /// someone removed it.
    fn root(&self, root: &Path) -> Result<()> {
        let there = match fs::symlink_metadata(root) {
            Ok(info) if !info.is_dir() => {
                return Err(protocol_error("invalid File receipt directory"));
            }
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(refused(&error)),
        };
        if there && self.rooted.load(Ordering::Acquire) {
            return Ok(());
        }
        fs::create_dir_all(root).map_err(|error| refused(&error))?;
        sync(root)?;
        self.rooted.store(true, Ordering::Release);
        Ok(())
    }
}

/// Only what earlier starts staged and no proof elected is disposable.
pub(super) fn recover(directory: &Path, claimant: &Claimant) -> Result<()> {
    let root = directory.join(ROOT);
    let entries = match fs::symlink_metadata(&root) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Ok(info) if info.is_dir() => fs::read_dir(root).map_err(|error| refused(&error))?,
        Ok(_) => return Err(protocol_error("invalid File receipt directory")),
        Err(error) => return Err(refused(&error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| refused(&error))?;
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(sender_of)
            .is_some_and(|who| claimant.is_earlier_start(who))
        {
            discard(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
