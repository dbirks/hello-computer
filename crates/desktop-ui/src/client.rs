//! The socket client. One Unix socket connection shared by both directions:
//! the reader thread owns it and the writer thread clones it for writing, so
//! the server's broadcasts can never pile up on a second, read-less socket.
//! When the connection drops the threads reconnect every second. Commands are
//! never replayed: while disconnected [`CmdOut::send`] says so and the pill
//! can tell the user the command was not sent.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    task::{Context, Poll, Waker},
    time::Duration,
};

use agent_types::session::{ClientMessage, ServerMessage, SessionCommand};

/// What the UI thread gets from the service threads.
#[derive(Debug)]
pub enum Inbound {
    Message(ServerMessage),
    Connected,
    Disconnected,
    /// A command the service will never see: dropped at a disconnect, so
    /// the pill can say it was not sent instead of letting it replay.
    Unsent,
}

/// Queue, waker and closed flag behind one mutex: checking the queue and
/// storing the waker under two locks would lose a message pushed in
/// between, since nobody would wake the receiver again.
struct Channel {
    inner: Mutex<Inner>,
}

struct Inner {
    queue: VecDeque<Inbound>,
    waker: Option<Waker>,
    closed: bool,
}

/// The sending half of the async channel. `Send`, so the socket threads can
/// use it; the waker is whatever `spawn_future_local` gave the future, the
/// same way glib's own futures are woken from other threads.
#[derive(Clone)]
pub struct AsyncSender {
    channel: Arc<Channel>,
}

/// The receiving half. Not `Send`; hand it to `glib::spawn_future_local`.
pub struct AsyncReceiver {
    channel: Arc<Channel>,
}

impl AsyncSender {
    pub fn send(&self, message: Inbound) {
        let waker = {
            // Recover from a poisoned lock instead of panicking: a panic in
            // one worker must not silence the UI.
            let mut inner = self.channel.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.queue.push_back(message);
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn close(&self) {
        let waker = {
            let mut inner = self.channel.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.closed = true;
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Future for AsyncReceiver {
    type Output = Option<Inbound>;

    fn poll(self: std::pin::Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        // Queue, waker and closed flag share one lock, so a push that lands
        // while polling either happens before the waker is stored or wakes
        // it: no wake-up can be lost between the two steps.
        let mut inner = self.channel.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(message) = inner.queue.pop_front() {
            return Poll::Ready(Some(message));
        }
        if inner.closed {
            return Poll::Ready(None);
        }
        inner.waker = Some(context.waker().clone());
        Poll::Pending
    }
}

/// The shared connection state: the live socket and the commands the UI
/// handed over while it was live. Both threads wait on the same condition
/// variable, so a reconnect wakes the writer at once.
struct Link {
    /// The reader's end of the live connection; the writer clones it.
    stream: Option<UnixStream>,
    /// Commands accepted while connected. Never a backlog: [`CmdOut::send`]
    /// refuses commands while `stream` is `None`, so nothing waits out a
    /// reconnect and an old goal cannot start minutes later.
    queue: VecDeque<ClientMessage>,
}

struct Shared {
    link: Mutex<Link>,
    changed: Condvar,
}

fn lock(link: &Mutex<Link>) -> MutexGuard<'_, Link> {
    // Recover from a poisoned lock instead of panicking: one thread failing
    // must not silence the other.
    link.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Returned by [`CmdOut::send`] when the socket was down at send time.
#[derive(Debug)]
pub struct NotConnected;

/// Where the UI side sends commands.
#[derive(Clone)]
pub struct CmdOut(Arc<Shared>);

impl CmdOut {
    /// Hands a command to the writer thread. Errors when the connection is
    /// down, so the pill can say the command was not sent; nothing is kept
    /// to replay after a reconnect.
    pub fn send(&self, message: ClientMessage) -> Result<(), NotConnected> {
        {
            let mut link = lock(&self.0.link);
            if link.stream.is_none() {
                return Err(NotConnected);
            }
            link.queue.push_back(message);
        }
        self.0.changed.notify_one();
        Ok(())
    }
}

pub struct Client {
    pub out: CmdOut,
    pub receiver: AsyncReceiver,
}

const RECONNECT: Duration = Duration::from_secs(1);

impl Client {
    /// Spawns the reader and writer threads and returns the UI-side handles.
    #[must_use]
    pub fn connect(path: PathBuf) -> Client {
        let channel = Arc::new(Channel {
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                waker: None,
                closed: false,
            }),
        });
        let shared = Arc::new(Shared {
            link: Mutex::new(Link {
                stream: None,
                queue: VecDeque::new(),
            }),
            changed: Condvar::new(),
        });

        let spawned = std::thread::Builder::new().name("ui-reader".into()).spawn({
            let (path, shared) = (path.clone(), Arc::clone(&shared));
            let sender = AsyncSender {
                channel: channel.clone(),
            };
            move || reader(path, shared, sender)
        });
        let writer = std::thread::Builder::new().name("ui-writer".into()).spawn({
            let shared = Arc::clone(&shared);
            let sender = AsyncSender {
                channel: channel.clone(),
            };
            move || writer(shared, sender)
        });
        if spawned.is_err() || writer.is_err() {
            // If a thread cannot start, close the channel so the UI future
            // ends instead of waiting forever.
            AsyncSender {
                channel: channel.clone(),
            }
            .close();
        }

        Client {
            out: CmdOut(shared),
            receiver: AsyncReceiver { channel },
        }
    }
}

/// Owns the socket. Reads server lines until the connection breaks, then
/// clears the shared stream and tries again every second.
fn reader(path: PathBuf, shared: Arc<Shared>, sender: AsyncSender) {
    loop {
        let Ok(stream) = UnixStream::connect(&path) else {
            sender.send(Inbound::Disconnected);
            std::thread::sleep(RECONNECT);
            continue;
        };
        // The reader keeps the original for reading; the clone is what the
        // writer clones again per command, so broadcasts never pile up on a
        // second socket nobody reads.
        let Ok(writable) = stream.try_clone() else {
            sender.send(Inbound::Disconnected);
            std::thread::sleep(RECONNECT);
            continue;
        };
        {
            let mut link = lock(&shared.link);
            link.stream = Some(writable);
        }
        sender.send(Inbound::Connected);
        shared.changed.notify_all();
        let mut lines = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if let Ok(message) = serde_json::from_str::<ServerMessage>(line.trim()) {
                sender.send(Inbound::Message(message));
            }
        }
        {
            let mut link = lock(&shared.link);
            link.stream = None;
        }
        shared.changed.notify_all();
        sender.send(Inbound::Disconnected);
        std::thread::sleep(RECONNECT);
    }
}

/// Whether a command may survive a disconnect: only Cancel, because it
/// stops the run instead of starting or answering one.
fn is_cancel(message: &ClientMessage) -> bool {
    matches!(message, ClientMessage::Command(SessionCommand::Cancel))
}

/// Drops every queued command except Cancel at a disconnect and tells the
/// UI about each drop, so an old goal or an old confirmation can never be
/// replayed against the next run.
fn purge(link: &mut Link, sender: &AsyncSender) {
    let mut kept = VecDeque::new();
    while let Some(message) = link.queue.pop_front() {
        if is_cancel(&message) {
            kept.push_back(message);
        } else {
            sender.send(Inbound::Unsent);
        }
    }
    link.queue = kept;
}

/// Writes queued commands on a clone of the live socket. A Cancel that
/// fails to write goes back to the head of the queue for the reconnect;
/// anything else is reported to the UI instead of surviving the break.
fn writer(shared: Arc<Shared>, sender: AsyncSender) {
    loop {
        let message = {
            let mut link = lock(&shared.link);
            loop {
                if link.stream.is_none() {
                    // The socket is down: keep only Cancel queued and tell
                    // the UI about the rest, then wait for the reconnect.
                    purge(&mut link, &sender);
                    link = shared
                        .changed
                        .wait(link)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                if link.queue.is_empty() {
                    // Nothing to write: wait for a command or a change.
                    link = shared
                        .changed
                        .wait(link)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                if let Some(message) = link.queue.pop_front() {
                    break message;
                }
            }
        };
        let Ok(json) = serde_json::to_string(&message) else {
            continue;
        };
        let writable = lock(&shared.link)
            .stream
            .as_ref()
            .and_then(|stream| stream.try_clone().ok());
        let Some(mut writable) = writable else {
            // The socket went down between pop and write: put it back.
            lock(&shared.link).queue.push_front(message);
            continue;
        };
        let result = writable
            .write_all(json.as_bytes())
            .and_then(|()| writable.write_all(b"\n"))
            .and_then(|()| writable.flush());
        if result.is_err() {
            if is_cancel(&message) {
                // Retry the Cancel after the reader reconnects, and stop
                // spinning on the broken socket by clearing it here too.
                let mut link = lock(&shared.link);
                link.queue.push_front(message);
                link.stream = None;
            } else {
                // Never replay a command across the break; let the UI say
                // it was not sent.
                sender.send(Inbound::Unsent);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::net::UnixListener,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
        task::Context,
        thread,
        time::Instant,
    };

    const RUNNING: &str = "{\"type\":\"status\",\"status\":{\"state\":\"running\"}}\n";
    const DONE: &str = "{\"type\":\"status\",\"status\":{\"state\":\"done\",\"message\":\"ok\"}}\n";

    fn start(goal: &str) -> ClientMessage {
        ClientMessage::Command(SessionCommand::Start { goal: goal.into() })
    }

    fn cancel() -> ClientMessage {
        ClientMessage::Command(SessionCommand::Cancel)
    }

    /// Polls the async receiver without a glib main loop.
    fn pump(receiver: &mut AsyncReceiver) -> Option<Inbound> {
        let mut context = Context::from_waker(std::task::Waker::noop());
        match std::pin::Pin::new(receiver).poll(&mut context) {
            Poll::Ready(value) => value,
            Poll::Pending => None,
        }
    }

    fn wait_for(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        check()
    }

    /// A test server on the path: greets each new client with one line and
    /// records every command it reads. `gone` ends the current connections
    /// so a second server can take the same path.
    struct TestServer {
        received: Arc<Mutex<Vec<ClientMessage>>>,
        gone: Arc<AtomicBool>,
    }

    fn spawn_server(path: &Path, greet: &str) -> TestServer {
        let received = Arc::new(Mutex::new(Vec::new()));
        let gone = Arc::new(AtomicBool::new(false));
        let (path_owned, greet, received_thread, gone_thread) = (
            path.to_path_buf(),
            greet.to_string(),
            Arc::clone(&received),
            Arc::clone(&gone),
        );
        thread::spawn(move || {
            // A dropped UnixListener leaves its file behind, and bind() to
            // an existing path fails, so clear the old one first.
            let _ = std::fs::remove_file(&path_owned);
            let listener = UnixListener::bind(&path_owned).expect("bind the socket");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            loop {
                if gone_thread.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream
                            .write_all(greet.as_bytes())
                            .and_then(|()| stream.flush());
                        let (stream, received_conn, gone_conn) = (
                            stream,
                            Arc::clone(&received_thread),
                            Arc::clone(&gone_thread),
                        );
                        thread::spawn(move || read_commands(stream, received_conn, gone_conn));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        TestServer { received, gone }
    }

    fn read_commands(
        stream: UnixStream,
        received: Arc<Mutex<Vec<ClientMessage>>>,
        gone: Arc<AtomicBool>,
    ) {
        stream.set_nonblocking(true).expect("nonblocking socket");
        let Ok(clone) = stream.try_clone() else {
            return;
        };
        let mut lines = BufReader::new(clone);
        let mut line = String::new();
        loop {
            if gone.load(Ordering::Relaxed) {
                break;
            }
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) => break,
                Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
                Ok(_) => {}
            }
            if let Ok(message) = serde_json::from_str::<ClientMessage>(line.trim()) {
                received.lock().expect("lock").push(message);
            }
        }
    }

    #[test]
    fn a_send_while_disconnected_says_it_was_not_sent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let client = Client::connect(dir.path().join("never.sock"));
        // No server ever listens, so nothing is queued and nothing replays.
        assert!(client.out.send(start("goal")).is_err());
        assert!(client.out.send(cancel()).is_err());
    }

    #[test]
    fn a_server_restart_reconnects_and_reads_the_new_socket() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("restart.sock");
        let first = spawn_server(&path, RUNNING);
        let client = Client::connect(path.clone());

        let mut receiver = client.receiver;
        let mut inbound = Vec::new();
        let greeted = wait_for(Duration::from_secs(4), || {
            pump(&mut receiver).is_some_and(|message| {
                inbound.push(message);
                inbound
                    .iter()
                    .any(|message| matches!(message, Inbound::Message(_)))
            })
        });
        assert!(greeted, "the first server's status never arrived");
        assert!(!first.gone.load(Ordering::Relaxed));
        first.gone.store(true, Ordering::Relaxed);

        let second = spawn_server(&path, DONE);
        let reconnected = wait_for(Duration::from_secs(5), || {
            pump(&mut receiver).is_some_and(|message| {
                inbound.push(message);
                inbound
                    .iter()
                    .filter(|message| matches!(message, Inbound::Message(_)))
                    .count()
                    >= 2
            })
        });
        assert!(reconnected, "the restarted server's status never arrived");
        let _ = second;
    }

    #[test]
    fn a_disconnect_keeps_only_cancel_queued() {
        let channel = Arc::new(Channel {
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                waker: None,
                closed: false,
            }),
        });
        let sender = AsyncSender {
            channel: Arc::clone(&channel),
        };
        let mut link = Link {
            stream: None,
            queue: VecDeque::from([
                start("old goal"),
                cancel(),
                ClientMessage::Command(SessionCommand::Confirm { approved: true }),
            ]),
        };
        purge(&mut link, &sender);
        assert_eq!(link.queue.len(), 1, "only Cancel may survive the break");
        assert!(matches!(
            link.queue[0],
            ClientMessage::Command(SessionCommand::Cancel)
        ));
        let mut receiver = AsyncReceiver { channel };
        let mut unsent = 0;
        while let Some(inbound) = pump(&mut receiver) {
            unsent += usize::from(matches!(inbound, Inbound::Unsent));
        }
        assert_eq!(unsent, 2, "both dropped commands must be reported");
    }

    #[test]
    fn the_async_channel_never_loses_a_message() {
        let channel = Arc::new(Channel {
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                waker: None,
                closed: false,
            }),
        });
        let hammer = AsyncSender {
            channel: Arc::clone(&channel),
        };
        thread::spawn(move || {
            for _ in 0..500 {
                hammer.send(Inbound::Message(
                    serde_json::from_str(RUNNING).expect("valid status line"),
                ));
            }
        });
        let mut receiver = AsyncReceiver { channel };
        let mut received = 0;
        let done = wait_for(Duration::from_secs(10), || {
            while let Some(inbound) = pump(&mut receiver) {
                received += usize::from(matches!(inbound, Inbound::Message(_)));
            }
            received >= 500
        });
        assert!(done && received == 500, "lost {received} of 500 messages");
    }

    #[test]
    fn a_cancel_right_after_a_restart_still_reaches_the_new_server() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cancel.sock");
        let first = spawn_server(&path, RUNNING);
        let client = Client::connect(path.clone());

        let connected = wait_for(Duration::from_secs(4), || {
            client.out.send(start("warm-up")).is_ok()
        });
        assert!(connected);
        first.gone.store(true, Ordering::Relaxed);

        let second = spawn_server(&path, RUNNING);
        // Wait for the reader to drop the old socket and take the new one,
        // so the cancel cannot land on the dying server by accident.
        let mut receiver = client.receiver;
        let mut seen_connected = 0;
        let reconnected = wait_for(Duration::from_secs(6), || {
            pump(&mut receiver).is_some_and(|message| {
                if matches!(message, Inbound::Connected) {
                    seen_connected += 1;
                }
                seen_connected >= 2
            })
        });
        assert!(reconnected, "the client never took the new socket");
        // The command goes out only once the client is back on a socket.
        let sent = wait_for(Duration::from_secs(5), || client.out.send(cancel()).is_ok());
        assert!(sent, "the cancel never got a socket");
        let delivered =
            wait_for(Duration::from_secs(3), || {
                second.received.lock().expect("lock").iter().any(|message| {
                    matches!(message, ClientMessage::Command(SessionCommand::Cancel))
                })
            });
        assert!(delivered, "the restarted server never saw the cancel");
    }
}
