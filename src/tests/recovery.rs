use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use transport::{Shared, Sharing, Verdict};

fn backed(dir: &Path, start: &NodeStart, ledger: &Shared) -> FileTransport {
    FileTransport::new(dir)
        .with_publications(ledger.publications())
        .on_node(start)
        .expect("built on its node")
}

#[expect(clippy::mem_forget, reason = "a crash leaves the claim in place")]
fn interrupted(receiver: &FileTransport) -> xcore::XmipMessageId {
    receiver.send("order.edi", b"first").expect("drop");
    let held = settled(receiver);
    let id = held[0].reserved_message.expect("reserved ID");
    std::mem::forget(held);
    id
}

#[test]
fn recovery_deletes_only_the_published_claim_even_when_the_name_is_reused() {
    let dir = Folder::new("published-claim");
    let start = node(0);
    let unused = Shared::checking(|_| panic!("live claim inspected"));
    let receiver = backed(&dir, &start, &unused);
    let id = interrupted(&receiver);
    let name = names(&dir).pop_first().expect("claimed");
    assert_eq!(
        transport::claim::claim_message(&name).expect("ID"),
        Some(id)
    );
    assert!(settled(&backed(&dir, &start, &unused)).is_empty());
    assert!(settled(&backed(&dir, &node(1), &unused)).is_empty());
    receiver.send("order.edi", b"second").expect("new file");
    // The new file's own claim is asked about too, as it is let go untold.
    let published = Shared::checking(move |asked| Ok(asked == id));
    let fresh = settled(&backed(&dir, &node(0), &published));
    assert_eq!(fresh.len(), 1);
    assert_ne!(fresh[0].reserved_message, Some(id));
    assert!(!dir.join(name).exists());
    assert_eq!(names(&dir).len(), 1);
}

#[test]
fn a_lookup_failure_keeps_the_claim_until_storage_answers() {
    let dir = Folder::new("unknown-claim");
    let outage = AtomicBool::new(true);
    let ledger = Shared::checking(move |_| {
        if outage.swap(false, Ordering::SeqCst) {
            return Err(transport::TransportError::retryable("outage"));
        }
        Ok(false)
    });
    let id = interrupted(&backed(&dir, &node(0), &ledger));
    let before = names(&dir);
    let restarted = backed(&dir, &node(0), &ledger);
    assert!(restarted.receive().expect("first listing").is_empty());
    assert_eq!(names(&dir), before);
    let fresh = settled(&restarted);
    assert_eq!(fresh.len(), 1);
    assert_ne!(fresh[0].reserved_message, Some(id));
}

/// A failed verdict may have lost only the Ledger's reply. Until 2026-12-25
/// its file went back at once, whatever the Ledger held.
#[test]
fn a_failed_verdict_asks_the_ledger_and_keeps_the_claim_until_it_answers() {
    let dir = Folder::new("failed-verdict");
    let outage = AtomicBool::new(true);
    let ledger = Shared::checking(move |_| {
        if outage.swap(false, Ordering::SeqCst) {
            return Err(transport::TransportError::retryable("outage"));
        }
        Ok(true)
    });
    let receiver = backed(&dir, &node(0), &ledger);
    receiver.send("order.edi", b"first").expect("drop");
    let (_, body, acknowledgement) = settled(&receiver).remove(0).into_parts();
    drop(body);
    let held = names(&dir);
    let unknown = (acknowledgement.acknowledge(Verdict::Failed)).expect_err("not known");
    assert!(unknown.retryable, "{unknown}");
    assert_eq!(names(&dir), held, "neither given back nor deleted");
    assert_eq!(receiver.held().len(), 1);
    assert!(receiver.receive().expect("listed").is_empty());
    assert!(names(&dir).is_empty(), "published, so consumed");
    assert_eq!(receiver.held().len(), 0);
}

#[test]
fn a_damaged_id_is_never_an_arrival_or_an_unpublished_claim() {
    let name = "order.edi.xmip-claim.node~start~bad.123";
    assert!(!transport::claim::may_arrive(name));
    assert!(transport::claim::claim_message(name).is_err());
}
