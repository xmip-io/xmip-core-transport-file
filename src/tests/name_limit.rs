use super::*;
use transport::{Shared, Sharing};

/// Its claimed name is past what a file system takes, itself not.
fn long() -> String {
    format!("{}.edi", "a".repeat(200))
}

#[test]
fn a_file_whose_claimed_name_is_too_long_is_left_and_told_of_once_and_the_rest_received() {
    let dir = Folder::new("name-limit");
    let ledger = Shared::checking(|_| Ok(false));
    let receiver = FileTransport::new(&*dir)
        .with_publications(ledger.publications())
        .on_node(&node(0))
        .expect("built on its node");
    fs::write(dir.join(long()), b"left").expect("dropped");
    receiver.send("order.edi", b"order").expect("dropped");
    let mut arrivals = settled(&receiver);
    assert_eq!(arrivals.len(), 1, "the rest is received");
    let taken = arrivals.remove(0).taken().expect("read and accepted");
    assert_eq!(taken.bytes, b"order");
    let turned = receiver.turned_away();
    assert_eq!(turned.artifacts.len(), 1, "{turned:?}");
    assert_eq!(turned.artifacts[0].name, long());
    assert!(!turned.artifacts[0].why.retryable);
    for _ in 0..3 {
        assert!(receiver.receive().expect("listed").is_empty());
    }
    assert!(receiver.turned_away().is_empty(), "told of once");
    assert!(dir.join(long()).exists(), "left where it lies");
}

/// A name in the operating system's own characters that no Unicode text is.
fn unreadable() -> std::ffi::OsString {
    cfg_select! {
        windows => {
            std::os::windows::ffi::OsStringExt::from_wide(&[0xd800, 0x2e, 0x65, 0x64, 0x69])
        }
        _ => {
            std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, b'.', b'e', b'd', b'i'])
        }
    }
}

#[test]
fn a_file_whose_name_is_no_unicode_is_left_and_told_of_once_and_the_rest_received() {
    let dir = Folder::new("name-unreadable");
    let receiver = FileTransport::new(&*dir);
    fs::write(dir.join(unreadable()), b"left").expect("dropped");
    receiver.send("order.edi", b"order").expect("dropped");
    assert_eq!(settled(&receiver).len(), 1, "the rest is received");
    let turned = receiver.turned_away();
    assert_eq!(turned.artifacts.len(), 1, "{turned:?}");
    assert!(turned.artifacts[0].name.contains(".edi"), "{turned:?}");
    assert!(turned.artifacts[0].why.message.contains("not Unicode"));
    receiver.receive().expect("listed");
    assert!(receiver.turned_away().is_empty(), "told of once");
    assert!(dir.join(unreadable()).exists(), "left where it lies");
}
