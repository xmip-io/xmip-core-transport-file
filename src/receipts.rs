//! A private destination inbox per Journey. Installing a nonempty directory
//! elects one complete Stream. Moving its only payload out is the handoff.
//! The proof stays even when the recipient immediately moves the target.
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use codec::digest::{Sha256, sha256};
use file::synced;
use transport::Outgoing;
use transport::claim::{Claimant, sender_of};
use transport::error::{Result, classify, protocol_error};
use xcore::spent::on_sync;

const ROOT: &str = ".xmip-receipts";
const BODY: &str = "stream";
const PROOF: &str = "proof";

fn refused(error: &io::Error) -> transport::TransportError {
    classify("File delivery receipt", error)
}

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

fn stage(folder: &Path, digest: Sha256, outgoing: &Outgoing<'_>) -> Result<[u8; 32]> {
    let mut writing = Writing {
        body: File::create_new(folder.join(BODY)).map_err(|error| refused(&error))?,
        digest,
    };
    outgoing.write_to(&mut writing)?;
    on_sync(|| writing.body.sync_all()).map_err(|error| refused(&error))?;
    let proof = writing.digest.finish();
    let marker = folder.join(PROOF);
    let mut file = File::create_new(&marker).map_err(|error| refused(&error))?;
    file.write_all(&proof).map_err(|error| refused(&error))?;
    on_sync(|| file.sync_all()).map_err(|error| refused(&error))?;
    sync(&marker)?;
    Ok(proof)
}

fn matching(folder: &Path, expected: &[u8; 32]) -> Result<()> {
    if !fs::symlink_metadata(folder)
        .map_err(|error| refused(&error))?
        .is_dir()
    {
        return Err(protocol_error("invalid Journey receipt directory"));
    }
    let proof = folder.join(PROOF);
    let info = fs::symlink_metadata(&proof).map_err(|error| refused(&error))?;
    if !info.is_file()
        || info.len() != 32
        || fs::read(proof).map_err(|error| refused(&error))? != expected
    {
        return Err(protocol_error("File receipt conflicts with this Journey"));
    }
    Ok(())
}

fn install(
    folder: &Path,
    claimant: &Claimant,
    digest: Sha256,
    outgoing: &Outgoing<'_>,
) -> Result<()> {
    if folder.try_exists().map_err(|error| refused(&error))? {
        let mut check = digest;
        outgoing.write_to(&mut check)?;
        outgoing.kept()?;
        return matching(folder, &check.finish());
    }
    let pending = claimant.sending("stage");
    let temp = folder.with_file_name(pending.name());
    fs::create_dir(&temp).map_err(|error| refused(&error))?;
    let result = (|| {
        let proof = stage(&temp, digest, outgoing)?;
        outgoing.kept()?;
        match fs::rename(&temp, folder) {
            Ok(()) => Ok(()),
            Err(_) if folder.try_exists().map_err(|error| refused(&error))? => {
                matching(folder, &proof)
            }
            Err(error) => Err(refused(&error)),
        }
    })();
    if temp.try_exists().map_err(|error| refused(&error))? {
        discard(&temp).map_err(|error| refused(&error))?;
    }
    result
}

fn publish(folder: &Path, path: &Path, outgoing: &Outgoing<'_>) -> Result<()> {
    // The destination must durably contain the decision before exposing bytes.
    sync(folder)?;
    let body = folder.join(BODY);
    match fs::rename(&body, path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // A concurrent sender or an earlier start moved it. Never take
            // an inaccessible inbox or a missing proof as success.
            if body.try_exists().map_err(|error| refused(&error))? || !folder.join(PROOF).is_file()
            {
                return Err(refused(&error));
            }
        }
        Err(error) => return Err(refused(&error)),
    }
    sync(path).and_then(|()| sync(&body)).inspect_err(|_| {
        outgoing.report(transport::outgoing::Delivery::Unconfirmed);
    })
}

pub(super) fn send(path: &Path, claimant: &Claimant, outgoing: &Outgoing<'_>) -> Result<()> {
    let key = outgoing
        .key()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| protocol_error("File receipts require a Journey key"))?;
    let digest = identity(path)?;
    let root = path.with_file_name(ROOT);
    fs::create_dir_all(&root).map_err(|error| refused(&error))?;
    if !fs::symlink_metadata(&root)
        .map_err(|error| refused(&error))?
        .is_dir()
    {
        return Err(protocol_error("invalid File receipt directory"));
    }
    sync(&root)?;
    let folder = root.join(codec::hex::encode(&sha256(key.as_bytes())));
    install(&folder, claimant, digest, outgoing)?;
    publish(&folder, path, outgoing)
}

fn discard(folder: &Path) -> io::Result<()> {
    for name in [BODY, PROOF] {
        match fs::remove_file(folder.join(name)) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
    }
    fs::remove_dir(folder)
}

/// Only pre-decision staging directories of earlier starts are disposable.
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
            && entry.file_type().map_err(|error| refused(&error))?.is_dir()
        {
            discard(&entry.path()).map_err(|error| refused(&error))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
