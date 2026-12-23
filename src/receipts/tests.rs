use super::*;
use file::temporary::Folder;
use std::path::PathBuf;
use transport::{NodeLocation, NodeStart};

fn sender(start: u128) -> Claimant {
    Claimant::of(&NodeStart::new(NodeLocation::new("tx"), start))
}

fn receipt(dir: &Path) -> PathBuf {
    dir.join(ROOT).join(codec::hex::encode(&sha256(b"journey")))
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
    assert!(!receipt(&dir).join(BODY).exists());
}

#[test]
fn interrupted_before_handoff_the_installed_stream_is_still_delivered() {
    let dir = Folder::new("receipt-resume");
    let path = dir.join("order");
    let folder = receipt(&dir);
    fs::create_dir(dir.join(ROOT)).expect("root");
    let stream = Outgoing::held(b"payload").keyed("journey");
    install(&folder, &sender(1), identity(&path).expect("name"), &stream).expect("installed");
    assert!(!path.exists());
    recover(&dir, &sender(2)).expect("restart");
    send(&path, &sender(2), &stream).expect("resume");
    assert_eq!(fs::read(path).expect("sent"), b"payload");
    assert!(!folder.join(BODY).exists());
}

#[test]
fn changed_content_or_name_and_missing_or_broken_proof_fail_closed() {
    let dir = Folder::new("receipt-conflict");
    let path = dir.join("order");
    let stream = Outgoing::held(b"first").keyed("journey");
    let me = sender(1);
    assert!(send(&path, &me, &Outgoing::held(b"unkeyed")).is_err());
    send(&path, &me, &stream).expect("sent");
    fs::remove_file(&path).expect("taken");
    assert!(send(&path, &me, &Outgoing::held(b"other").keyed("journey")).is_err());
    assert!(send(&dir.join("other"), &me, &stream).is_err());
    let marker = receipt(&dir).join(PROOF);
    fs::write(&marker, b"broken").expect("damage");
    assert!(send(&path, &me, &stream).is_err());
    fs::remove_file(marker).expect("missing");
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
    assert_eq!(fs::read_dir(dir.join(ROOT)).expect("root").count(), 0);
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
    assert_eq!(
        fs::read_dir(dir.join(ROOT)).expect("one decision").count(),
        1
    );
}

#[test]
fn startup_cleans_only_stages_left_by_earlier_starts_of_this_sender() {
    let dir = Folder::new("receipt-cleanup");
    let root = dir.join(ROOT);
    fs::create_dir(&root).expect("root");
    let old = sender(1);
    let current = sender(2);
    let other = Claimant::of(&NodeStart::new(NodeLocation::new("other"), 1));
    let stage_for = |who: &Claimant| {
        let path = root.join(who.sending("stage").name());
        fs::create_dir(&path).expect("stage");
        fs::write(path.join(BODY), b"partial").expect("body");
        path
    };
    let abandoned = stage_for(&old);
    let active = stage_for(&current);
    let foreign = stage_for(&other);
    recover(&dir, &current).expect("restart");
    assert!(!abandoned.exists());
    assert!(active.exists());
    assert!(foreign.exists());
}
