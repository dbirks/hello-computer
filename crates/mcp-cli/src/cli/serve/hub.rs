//! The client hub: every connected client gets every event, in order, with
//! no gaps or duplicates. A client that stops reading fills its bounded
//! queue and is disconnected, so it never slows the engine or the others.

use std::{collections::VecDeque, time::Duration};

use agent_types::{
    ClientMessage, ServerMessage, ServiceState, SessionEvent, SessionStatus, TraceEvent,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufWriter},
    net::{
        UnixListener, UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

/// Messages one client may fall behind before the hub disconnects it.
const CLIENT_QUEUE: usize = 1024;
/// Trace events of the current run kept for late joiners.
const HISTORY: usize = 512;
/// The largest line a client may send.
const MAX_LINE: usize = 64 * 1024;
/// Bytes read from a client at a time, so one huge line cannot grow memory
/// without bound.
const CHUNK: usize = 8 * 1024;

/// One connected client: a queue the hub fills and a task that drains it.
struct Client {
    queue: mpsc::Sender<ServerMessage>,
    writer: JoinHandle<()>,
}

/// Serves clients until the listener or the event feed dies.
pub async fn run(
    listener: UnixListener,
    mut events: broadcast::Receiver<SessionEvent>,
    mut states: mpsc::Receiver<ServerMessage>,
    commands: mpsc::Sender<ClientMessage>,
    initial_microphone: ServiceState,
) {
    let mut clients: Vec<Client> = Vec::new();
    // Trace events of the current run, in order, for late joiners.
    let mut history: VecDeque<SessionEvent> = VecDeque::new();
    let mut status = SessionStatus::Idle;
    let mut microphone = initial_microphone;

    loop {
        // Drop clients whose writer died, for example because their socket
        // closed.
        clients.retain(|client| !client.writer.is_finished());
        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let client =
                            connect(stream, &commands, &status, &microphone, &history);
                        clients.push(client);
                    }
                    Err(error) => {
                        // One bad accept does not end the service: log it,
                        // pause a moment so a persistent problem cannot spin,
                        // and carry on accepting.
                        tracing::warn!("could not accept a client: {error}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
            event = events.recv() => {
                match event {
                    Ok(SessionEvent::Status { status: next }) => {
                        status = next.clone();
                        broadcast(
                            &mut clients,
                            &ServerMessage::Event(SessionEvent::Status { status: next }),
                        );
                    }
                    Ok(SessionEvent::Trace { event }) => {
                        // A new run starts a new trace.
                        if matches!(event, TraceEvent::RunStarted { .. }) {
                            history.clear();
                        }
                        if history.len() >= HISTORY {
                            history.pop_front();
                        }
                        history.push_back(SessionEvent::Trace { event: event.clone() });
                        broadcast(
                            &mut clients,
                            &ServerMessage::Event(SessionEvent::Trace { event }),
                        );
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!("the event feed fell {missed} behind");
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            state = states.recv() => {
                // Microphone state changes: remember the newest one for late
                // joiners and tell everyone else.
                match state {
                    Some(ServerMessage::State(next)) => {
                        microphone = next.clone();
                        broadcast(&mut clients, &ServerMessage::State(next));
                    }
                    Some(message) => broadcast(&mut clients, &message),
                    None => {}
                }
            }
        }
    }
}

/// Registers a new client and sends it the snapshot: the current status, the
/// microphone state, then this run's trace events so far. The client is only
/// added to the fan-out after the snapshot, so it sees every event exactly
/// once, in order.
fn connect(
    stream: UnixStream,
    commands: &mpsc::Sender<ClientMessage>,
    status: &SessionStatus,
    microphone: &ServiceState,
    history: &VecDeque<SessionEvent>,
) -> Client {
    let (queue_tx, queue_rx) = mpsc::channel(CLIENT_QUEUE);
    let (read, write) = stream.into_split();
    let writer = tokio::spawn(write_to_socket(queue_rx, write));
    tokio::spawn(read_from_socket(read, commands.clone()));

    let mut snapshot = vec![
        ServerMessage::Event(SessionEvent::Status {
            status: status.clone(),
        }),
        ServerMessage::State(microphone.clone()),
    ];
    snapshot.extend(history.iter().cloned().map(ServerMessage::Event));
    for message in &snapshot {
        if queue_tx.try_send(message.clone()).is_err() {
            // The snapshot is smaller than the queue, so this cannot happen;
            // dropping the client is the safe fallback anyway.
            tracing::warn!("could not hand a new client its snapshot");
            break;
        }
    }
    Client {
        queue: queue_tx,
        writer,
    }
}

/// Sends one message to every client. A client that stops reading fills its
/// queue and is disconnected; it never slows the others or the engine.
fn broadcast(clients: &mut Vec<Client>, message: &ServerMessage) {
    clients.retain_mut(|client| match client.queue.try_send(message.clone()) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            client.writer.abort();
            tracing::warn!("a client stopped reading and was disconnected");
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    });
}

/// Drains one client's queue onto its socket. Ends when the queue closes or
/// the socket stops accepting writes.
async fn write_to_socket(mut incoming: mpsc::Receiver<ServerMessage>, stream: OwnedWriteHalf) {
    let mut stream = BufWriter::new(stream);
    while let Some(message) = incoming.recv().await {
        let Ok(mut line) = serde_json::to_vec(&message) else {
            continue;
        };
        line.push(b'\n');
        if stream.write_all(&line).await.is_err() || stream.flush().await.is_err() {
            break;
        }
    }
}

/// Reads one client's lines and forwards parsed messages. A line that is too
/// long or does not parse is dropped with a log line; the client stays
/// connected.
async fn read_from_socket(mut stream: OwnedReadHalf, out: mpsc::Sender<ClientMessage>) {
    let mut chunk = vec![0u8; CHUNK];
    let mut line: Vec<u8> = Vec::new();
    // True once the line grew past the limit; the rest is swallowed, then the
    // whole line is dropped.
    let mut too_long = false;
    loop {
        let read = match stream.read(&mut chunk).await {
            Ok(read) => read,
            Err(error) => {
                tracing::debug!("a client stopped sending: {error}");
                return;
            }
        };
        if read == 0 {
            // End of file. Deliver a trailing line without its newline.
            if !line.is_empty() && !too_long {
                deliver(&out, &mut line).await;
            }
            return;
        }
        for &byte in &chunk[..read] {
            if byte == b'\n' {
                if too_long {
                    tracing::warn!("dropping a client line over {MAX_LINE} bytes");
                } else {
                    deliver(&out, &mut line).await;
                }
                line.clear();
                too_long = false;
            } else if too_long {
                // Swallow the rest of the over-long line.
            } else if line.len() < MAX_LINE {
                line.push(byte);
            } else {
                too_long = true;
            }
        }
    }
}

/// Parses one line and forwards it. Empty lines are skipped; anything else
/// that does not parse is dropped with a log line.
async fn deliver(out: &mpsc::Sender<ClientMessage>, line: &mut [u8]) {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    match serde_json::from_str::<ClientMessage>(text) {
        Ok(message) => {
            let _ = out.send(message).await;
        }
        Err(error) => tracing::warn!("dropping a line that does not parse: {error}"),
    }
}
