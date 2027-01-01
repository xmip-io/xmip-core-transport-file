# xmip-core-transport-file

Files in a directory: one file is one Stream, its name beside it. A Receive Location lists a drop directory, claims each finished file, hands it up as a reader and deletes it once the runtime accepts it; a Send Location writes each Message as a file in a directory, beside its target first and renamed into place once whole. It is the file family's reference: FTP and SFTP claim files by the same sequence, and they, SMB and NFS put sent files in place by it, the transport capability's (`transport::claim`), which this crate says in a file system's words (`src/directory.rs`, `src/sending.rs`). A technology of [xmip-core-transport](https://github.com/xmip-io/xmip-core-transport).

A Location is entered by its address (ADR-0064, amendment 2026-10-28): a path, `/var/xmip/in` or `C:\xmip\in`, or a `file://` URI (Uniform Resource Identifier, RFC 8089): `file:///var/xmip/in` is `/var/xmip/in`, `file:///C:/xmip/in` is `C:/xmip/in`, and `file://host/share/in` the share `//host/share/in` (`FileTransport::own_terms`). An address with no scheme is always the file transport's. The address is a Receive Location's drop directory and a Send Location's directory it writes in, so the transport learns its side as it is built (`Configured::sided`). The origin URI is `file://` and the dropped path with forward slashes: `file:///C:/in/order.edi`.

## Told

A receive lists the drop directory and returns at once (`Transport::waiting` is `Polled`), and names the drop directory as what tells of a change (`Transport::notice`). The runtime watches it with the operating system's change notification, Windows' own, inotify on Linux and Android, kqueue on macOS and the BSDs (`runtime::directory_watch`), and after a receive that found nothing rests until a file lands, or for its recovery sweep, `[tuning] receive_sweep`, where none does (ADR-0024, amendment 2026-10-20). A drop directory not there yet is polled at `[tuning] receive_poll` until it is, then watched; meanwhile a receive finds nothing, which is no failure.

## The claim

A file is taken once it is finished, and by one node (ADR-0024). The sequence, the stability check, the turn, the claimed name, the return and a starting node's recovery, is the capability's (`transport::claim`); what this crate writes is how a file system takes each step (`src/directory.rs`):

- **Finished.** On Windows a listing takes a file once no handle writes it: its turn is the dropped file held open to write, sharing reading and deleting and never writing, which the system refuses while a producer or another claimant holds it (`src/holding.rs`; ADR-0024, amendment 2026-10-21). A file renamed in whole, or closed, is taken by the listing its change wakes, and one a producer still writes, paused or not, never is. On Linux and macOS a listing takes a file only where its length and modification time are what the listing before found, so a file still growing is left.
- **The turn.** Elsewhere, and on Windows where that open is refused for anything but another's handle, the turn is a file, `<name>.xmip-claim`, created only where none of its name exists and holding its claimant's name.
- **The claim** is a rename to a name recording the node, which start of it claimed, and the time. A claimed name and a turn are never an arrival.
- **A return** is a hard link under the dropped name, which the file system makes only where that name is free, then the claimed name removed. A rename replaces what it lands on, and the renames that refuse are C calls this crate does not make (ADR-0050), so on a file system that makes no hard link (FAT, exFAT, some network shares) a returned file is held instead, its why saying so.

A receive claims no more files than the runtime has room for (`Transport::receive_up_to`); the rest stay as dropped for the next listing. The node and its start are the ones the runtime names as it builds the transport (`Configured::on_node`): a Receive Location checks its node's earlier claims and removes their turns and any file their sends left half sent there; what this start holds through another Location is left (ADR-0024, amendment 2026-11-22). A transport built outside a node, a loopback or a test, claims in its process's name.

With the Ledger attached the temporary name ends in
`~<start>~<message-id>.<nanoseconds>`. Reserve 33 additional filename
characters for the Message ID and its separator. A file whose own name is
within the file system's limit and whose claimed name is past it is left
where it lies and audited once, while it lies there unchanged, by its name
and why; the Location receives the rest. So is one whose name is no
Unicode text, which Xmip could not name back: renamed, it is received. On restart the first
listing removes a published claim, returns an unpublished one and leaves
an undecided one for a later listing. An older claim without an ID follows
the original return rule. The dropped filename can be reused immediately.

## Acknowledgement

A file is consumed only after the runtime's whole receive cycle. A receive hands each claimed file back as a reader over it, opened when the runtime first reads it, so a drop directory of many files holds one handle per file being read.

- `Accepted` deletes it: the Stream is Xmip's.
- `Refused` returns it under its dropped name, and the Location does not receive it again while its length and modification time are as refused; written again, it is a new arrival. A refusal at a transport gate keeps nothing in Xmip (runtime-model section 5), so the file is the only copy, and a drop directory has no refused place to move it to. The memory lives in the transport alone: a node started again, or another node, receives the file once more.
- `Failed`, or an arrival let go without a verdict, returns it, and a later receive finds it again.

Where a newer file has taken the dropped name meanwhile, the file is held under its claimed name with why (`FileTransport::held`), the verdict's telling fails retryable with the same why, and the file goes back as soon as the name is free: right after the Location consumes a file, and at every receive before the listing. Returned, it is an arrival again; one refused is remembered as refused first.

A dropped file's arrival carries the name it was dropped under as `file.name` (`context::property::FILE_NAME`), when it was last written as `file.modified`, and, on Unix, its owner's user and group identifiers and its permission bits: the circumstance an implied identity is checked against (ADR-0019 clause 8). A Windows file's owner is a security descriptor only an unsafe call reads, so nothing is carried there.

## Send

A Send Location's address names a directory, made where the first file written there finds it missing. Each Message is written there under the name the file family gives (`transport::file_name`; ADR-0024, amendments 2026-10-20, 2026-10-21 and 2026-12-02): the name it was received under, `file.name` in its context; else the Location's `name` pattern, `{message}` in it the Message's identifier; else the identifier alone. A name naming a path (`..`, `sub/order.edi`), the pattern's as any other, is refused in words, permanently, and nothing is written. A test or a tool that sends bytes it holds names the file itself, as the send's target.

```toml
[[applications.send_ports]]
name = "Out"
node = "<node>"
address = "out"                  # out/order-1001.edi, for order-1001.edi dropped in
[applications.send_ports.settings]
name = "order-{message}.edi"     # out/order-<identifier>.edi, for one received otherwise
```

By default a send writes the file beside its target, in the same directory, under a name no listing takes, the target's name, the mark `.xmip-sending.` and the node and start that write it (`Claimant::sending`), as the Message is read from the Ledger, a piece at a time (`Sending::Streamed`). It syncs the file, waits until what the Message is sent under is durable in the Ledger (`Outgoing::kept`, `Transport::holds_back`; ADR-0018, amendments 2026-10-20 and 2026-11-12), renames it over the target in one step and syncs the directory, each sync counted as time spent waiting on storage (`xcore::spent::on_sync`; ADR-0018, amendment 2026-11-09). A receiver finds the target as it was before or whole, never half written. A file already of the target's name is replaced: two Messages received under one name leave the last one's file. A failure before rename leaves the target unchanged. A lost acknowledgement after rename can cause another delivery with plain drops.

A process that dies between the write and the rename leaves the written file, and its node removes it as it starts again (`FileTransport::on_node`): a Send Location in the directory its address names, a Receive Location in its drop directory. Another node's file is never removed, nor one this start wrote, nor one a send of the same process is still writing.

## Security

- **The wire.** The host's, both ways: the file system's permissions and accounts on the directory.
- **What it presents.** Nothing. A Location naming a `secret` is refused as the node starts.
- **Not spoken yet.** Nothing: a directory has no protocol of its own to protect it or to prove who Xmip is (open problem 278).

## The declaration

`src/declaration.rs` declares the settings below and the scheme `file`, which `Configured` reads; the crate builds with its `declaration` feature alone, as the capability's guide says: [The declaration](https://github.com/xmip-io/xmip-core-transport/blob/main/doc/adding-a-transport.md#the-declaration). `name` is the capability's pattern, `transport::file_name::PATTERN`, so the declaration takes the capability with it.

| setting | side | default | what it sets |
| --- | --- | --- | --- |
| `name` | send | optional | the pattern a file is named by, `{message}` its identifier |
| `receipts` | send | `none` | `journey` enables shared destination receipts |

### Recovering a Send after a blackout

Set `receipts = "journey"` in the File Send Location settings when
all senders use the same destination and Journey key. The sender stages
the Stream under `.xmip-receipts`, then moves it once to the usual name.
A retry compares the filename and bytes with the saved proof. It can
finish a pending move even after a restart. A consumer that already
took the file will see no new copy from that retry.

Reserve this directory for Xmip. Consumers must leave its contents
alone. Only use this mode on a filesystem that supports atomic local
renames, hard links and directory sync. Each Journey retains one small
proof file. Keep them while any retry or
Resume remains possible. Only retire receipts once the corresponding
Journeys cannot run again. Deleting a pending Stream can cause loss.
Deleting a receipt can cause a repeat. Independent directories do not
share evidence. Plain drops keep the original retry behavior.

## Verification

The included workflow is manual-only and calls the versioned shared workflow at
`xmip-io/.github@v1`.
