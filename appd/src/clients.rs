//! Window connections: an acceptor thread, plus a reader thread and a writer
//! thread per client, so a slow client never blocks the core.

use std::io::{self, BufReader, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use proto::{MAX_WINDOW_FRAME, read_frame, write_frame};
use serde_json::{Value, json};

use crate::core::Msg;
use crate::log::Repeated;
use crate::sys::{self, log};

/// A client whose unsent output exceeds this is dropped.
const MAX_QUEUED_BYTES: usize = 128 << 20;

/// The core's side of one client: a queue into its writer thread.
pub struct ClientHandle {
    tx: Sender<Arc<[u8]>>,
    queued: Arc<AtomicUsize>,
    stream: UnixStream,
}

fn try_reserve(queued: &AtomicUsize, add: usize, limit: usize) -> bool {
    let mut current = queued.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(add).filter(|&next| next <= limit) else {
            return false;
        };
        match queued.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

impl ClientHandle {
    /// Queues one encoded frame. `false` means the client is gone or too slow
    /// and must be dropped.
    pub fn send(&self, bytes: &Arc<[u8]>) -> bool {
        if !try_reserve(&self.queued, bytes.len(), MAX_QUEUED_BYTES) {
            return false;
        }
        if self.tx.send(Arc::clone(bytes)).is_err() {
            self.queued.fetch_sub(bytes.len(), Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Closes the socket; both client threads then end.
    pub fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Tells a program that is not signed like the service why its connection ends. It is told nothing
/// else, and nothing it sends is read.
fn refuse(mut stream: UnixStream) {
    let why = json!({"type": "refused", "code": "other_signer",
        "error": "this program and the Bate service are from different builds: they are not signed alike"});
    // The line fits in the empty buffer of a new socket, so this does not wait for the program.
    let _ = write_frame(&mut stream, &why, MAX_WINDOW_FRAME);
}

pub fn accept_loop(listener: UnixListener, tx: Sender<Msg>) {
    static OTHER_USER: Repeated = Repeated::new("refused a connection from another user");
    static OTHER_SIGNER: Repeated =
        Repeated::new("refused a connection from a program not signed like the service");
    let mut next_id = 0u64;
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                log!("accept failed: {e}");
                thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        if !sys::peer_is_self(&stream) {
            OTHER_USER.write();
            continue;
        }
        // With a certificate-signed service, only a window signed with the same one connects.
        if !proto::signer::peer_is_same_signer(&stream) {
            OTHER_SIGNER.write();
            refuse(stream);
            continue;
        }
        next_id += 1;
        if let Err(e) = serve(stream, next_id, &tx) {
            log!("client {next_id}: cannot start: {e}");
        }
    }
}

fn serve(stream: UnixStream, id: u64, tx: &Sender<Msg>) -> io::Result<()> {
    let reader_stream = stream.try_clone()?;
    let writer_stream = stream.try_clone()?;
    let (out_tx, out_rx) = mpsc::channel::<Arc<[u8]>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let handle = ClientHandle {
        tx: out_tx,
        queued: Arc::clone(&queued),
        stream,
    };
    // Registered before the reader exists, so the core sees the client first.
    tx.send(Msg::ClientConnected { id, handle })
        .map_err(|_| io::Error::other("core is gone"))?;
    thread::spawn(move || write_loop(writer_stream, out_rx, queued));
    let tx = tx.clone();
    thread::spawn(move || read_loop(reader_stream, id, tx));
    Ok(())
}

fn write_loop(mut stream: UnixStream, rx: mpsc::Receiver<Arc<[u8]>>, queued: Arc<AtomicUsize>) {
    for bytes in rx {
        let sent = stream.write_all(&bytes).and_then(|()| stream.flush());
        queued.fetch_sub(bytes.len(), Ordering::AcqRel);
        if sent.is_err() {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn read_loop(stream: UnixStream, id: u64, tx: Sender<Msg>) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    loop {
        let msg = match read_frame::<Value>(&mut reader, MAX_WINDOW_FRAME, &mut buf) {
            Ok(Some(frame)) if frame.is_object() => Msg::ClientFrame { id, frame },
            Ok(Some(_)) => Msg::ClientGarbage { id },
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Msg::ClientGarbage { id },
            // Over the cap (the rest of the line is unread) or a broken socket.
            Err(e) => {
                log!("client {id}: closing: {e}");
                if matches!(e.raw_os_error(), Some(libc::EBADF | libc::ENOTSOCK)) {
                    // The socket is still ours, so something closed a descriptor that was not its
                    // own (#769). What has the number now is the trace it left.
                    let fd = reader.get_ref().as_raw_fd();
                    log!("client {id}: descriptor {fd} is now {}", sys::held_by(fd));
                    // Not closed again: that would take it from its new owner. The writer's end
                    // of the connection, closed when the core lets the client go, ends it.
                    std::mem::forget(reader);
                }
                break;
            }
        };
        if tx.send(msg).is_err() {
            return;
        }
    }
    let _ = tx.send(Msg::ClientGone { id });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_reserve_enforces_limit_without_overflow_or_leak() {
        let queued = AtomicUsize::new(0);
        assert!(!try_reserve(&queued, 101, 100));
        assert_eq!(queued.load(Ordering::Acquire), 0);
        assert!(!try_reserve(&queued, usize::MAX, 100));
        assert_eq!(queued.load(Ordering::Acquire), 0);

        assert!(try_reserve(&queued, 64, 100));
        assert_eq!(queued.load(Ordering::Acquire), 64);
        assert!(!try_reserve(&queued, 37, 100));
        assert_eq!(queued.load(Ordering::Acquire), 64);
        assert!(!try_reserve(&queued, usize::MAX, 100));
        assert_eq!(queued.load(Ordering::Acquire), 64);

        assert!(try_reserve(&queued, 36, 100));
        assert_eq!(queued.load(Ordering::Acquire), 100);
        assert!(!try_reserve(&queued, 1, 100));
        assert_eq!(queued.load(Ordering::Acquire), 100);
    }

    #[test]
    fn send_over_cap_rejects_and_keeps_queued_at_zero() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let handle = ClientHandle {
            tx,
            queued: Arc::clone(&queued),
            stream,
        };

        let oversized: Arc<[u8]> = Arc::from(vec![0u8; MAX_QUEUED_BYTES + 1]);
        assert!(!handle.send(&oversized));
        assert_eq!(queued.load(Ordering::Acquire), 0);
        assert!(rx.try_recv().is_err());

        let small: Arc<[u8]> = Arc::from(b"hello".as_slice());
        assert!(handle.send(&small));
        assert_eq!(queued.load(Ordering::Acquire), 5);
        assert_eq!(rx.try_recv().unwrap().as_ref(), b"hello");
    }

    #[test]
    fn send_to_dropped_receiver_rolls_back_queued_to_zero() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let queued = Arc::new(AtomicUsize::new(0));
        let handle = ClientHandle {
            tx,
            queued: Arc::clone(&queued),
            stream,
        };

        let frame: Arc<[u8]> = Arc::from(b"frame".as_slice());
        assert!(!handle.send(&frame));
        assert_eq!(queued.load(Ordering::Acquire), 0);
    }
}
