use super::*;
use file::temporary::Folder;
use std::cell::RefCell;
use transport::{NodeLocation, NodeStart};

fn sender(start: u128) -> Claimant {
    Claimant::of(&NodeStart::new(NodeLocation::new("tx"), start))
}

/// Sent by a Send Location that has sent nothing before.
fn send(path: &Path, claimant: &Claimant, outgoing: &Outgoing<'_>) -> Result<()> {
    Receipts::default().send(path, claimant, outgoing)
}

fn receipt(dir: &Path) -> PathBuf {
    dir.join(ROOT).join(codec::hex::encode(&sha256(b"journey")))
}

/// Everything in the receipt directory of `dir`.
fn kept(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir.join(ROOT))
        .expect("the receipt directory")
        .map(|entry| entry.expect("an entry").path())
        .collect()
}

#[test]
fn retry_after_consumption_does_not_repeat_or_replace_a_newer_file() {
    let dir = Folder::new("receipt-retry");
    let path = dir.join("order");
    let stream = Outgoing::held(b"first").keyed("journey");
    send(&path, &sender(1), &stream).expect("sent");
    fs::remove_file(&path).expect("consumer took it");
    send(&path, &sender(2), &stream).expect("retry after blackout");
    assert!(!path.exists());
    let other = Outgoing::held(b"second").keyed("another");
    send(&path, &sender(2), &other).expect("new Journey");
    send(&path, &sender(3), &stream).expect("old retry");
    assert_eq!(fs::read(&path).expect("read"), b"second");
    assert_eq!(kept(&dir).len(), 2, "a proof of each Journey alone");
}

/// Problem 716: a virus scanner reads what was just written, and Windows
/// refused to rename the folder it was in.
#[test]
fn a_program_reading_what_is_staged_does_not_fail_the_send() {
    let dir = Folder::new("receipt-read");
    let path = dir.join("order");
    let readers = RefCell::new(Vec::new());
    let read = || {
        let open = |path: PathBuf| File::open(path).expect("a reader");
        readers
            .borrow_mut()
            .extend(kept(&dir).into_iter().map(open));
        Ok(())
    };
    let stream = Outgoing::held(b"first").keyed("journey").kept_by(&read);
    send(&path, &sender(1), &stream).expect("sent while it is read");
    assert_eq!(readers.borrow().len(), 2, "the Stream and its proof");
    assert_eq!(fs::read(&path).expect("sent"), b"first");
}

#[test]
fn interrupted_before_handoff_the_elected_stream_is_still_delivered() {
    let dir = Folder::new("receipt-resume");
    let path = dir.join("order");
    fs::create_dir(dir.join(ROOT)).expect("root");
    let stream = Outgoing::held(b"payload").keyed("journey");
    let digest = identity(&path).expect("name");
    let body = elected(&receipt(&dir), &sender(1), digest, &stream).expect("elected");
    assert!(!path.exists());
    recover(&dir, &sender(2)).expect("restart");
    assert!(body.exists(), "the only copy is never a leftover");
    send(&path, &sender(2), &stream).expect("resume");
    assert_eq!(fs::read(path).expect("sent"), b"payload");
    assert_eq!(kept(&dir), [receipt(&dir)]);
}

#[test]
fn changed_content_or_name_and_a_broken_proof_fail_closed() {
    let dir = Folder::new("receipt-conflict");
    let path = dir.join("order");
    let stream = Outgoing::held(b"first").keyed("journey");
    let me = sender(1);
    assert!(send(&path, &me, &Outgoing::held(b"unkeyed")).is_err());
    send(&path, &me, &stream).expect("sent");
    fs::remove_file(&path).expect("taken");
    assert!(send(&path, &me, &Outgoing::held(b"other").keyed("journey")).is_err());
    assert!(send(&dir.join("other"), &me, &stream).is_err());
    let proof = receipt(&dir);
    let whole = fs::read(&proof).expect("the proof");
    let digest = &whole[..DIGEST];
    for broken in [
        b"broken".to_vec(),
        digest.to_vec(),
        [digest, b"../order"].concat(),
    ] {
        fs::write(&proof, broken).expect("damage");
        assert!(send(&path, &me, &stream).is_err());
    }
    fs::remove_file(&proof).expect("damage");
    fs::create_dir(&proof).expect("a folder in its place");
    assert!(send(&path, &me, &stream).is_err());
    assert!(!path.exists());
}

#[test]
fn a_failed_fence_publishes_neither_receipt_nor_file() {
    let dir = Folder::new("receipt-fence");
    let path = dir.join("order");
    let stream = Outgoing::held(b"first")
        .keyed("journey")
        .kept_by(&|| Err(protocol_error("lost")));
    assert!(send(&path, &sender(1), &stream).is_err());
    assert!(!path.exists());
    assert_eq!(kept(&dir), [] as [PathBuf; 0]);
}

/// The receipt directory is put on disk once, and made and put there again
/// where someone removed it under a Send Location that goes on sending.
#[test]
fn a_receipt_directory_removed_between_two_sends_is_made_again() {
    let dir = Folder::new("receipt-removed");
    let receipts = Receipts::default();
    let me = sender(1);
    let one = Outgoing::held(b"first").keyed("journey");
    receipts.send(&dir.join("one"), &me, &one).expect("sent");
    fs::remove_dir_all(dir.join(ROOT)).expect("removed");
    let two = Outgoing::held(b"second").keyed("another");
    receipts.send(&dir.join("two"), &me, &two).expect("sent");
    assert_eq!(fs::read(dir.join("two")).expect("read"), b"second");
    assert_eq!(kept(&dir).len(), 1, "the proof of the second Journey");
}

#[test]
fn concurrent_senders_share_one_handoff() {
    let dir = Folder::new("receipt-race");
    let path = dir.join("order");
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let start = |id| {
            let ready = || {
                barrier.wait();
                Ok(())
            };
            let stream = Outgoing::held(b"same").keyed("journey").kept_by(&ready);
            send(&path, &sender(id), &stream).expect("delivered");
        };
        scope.spawn(move || start(1));
        start(2);
    });
    assert_eq!(fs::read(path).expect("one file"), b"same");
    assert_eq!(kept(&dir), [receipt(&dir)], "one decision");
}

#[test]
fn startup_cleans_only_stages_left_by_earlier_starts_of_this_sender() {
    let dir = Folder::new("receipt-cleanup");
    let root = dir.join(ROOT);
    fs::create_dir(&root).expect("root");
    let current = sender(2);
    let other = Claimant::of(&NodeStart::new(NodeLocation::new("other"), 1));
    let key = codec::hex::encode(&sha256(b"journey"));
    let stage_for = |who: &Claimant| {
        let path = root.join(who.sending(&key).name());
        fs::write(&path, b"partial").expect("stage");
        path
    };
    let abandoned = stage_for(&sender(1));
    let active = stage_for(&current);
    let foreign = stage_for(&other);
    recover(&dir, &current).expect("restart");
    assert!(!abandoned.exists());
    assert!(active.exists());
    assert!(foreign.exists());
}
