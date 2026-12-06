// SPDX-License-Identifier: GPL-3.0-or-later

//! The bus broker's process (ADR-0166, decision 1): `warpine --bus-server
//! <session dir>`, started on demand by the first client and ending
//! [`IDLE_GRACE`] after the last one left.
//!
//! - **Threads.** One accepts connections; one per client reads its
//!   packets; one per client writes what the broker sends it, from a queue
//!   of at most [`MAX_QUEUED`] packets — a client that lets it fill is
//!   dropped, so one slow reader cannot stall the bus. The main thread owns
//!   the [`Broker`] and handles the events in order.
//! - **Peers** must be of this process's user (`SO_PEERCRED`); the socket
//!   is mode 0600 in the private session directory.
//! - **Stopping** takes the bus lock first, as a starting client holds it
//!   while it connects, and stops only if no connection came meanwhile.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use super::broker::{Broker, ClientId, Effects};
use super::proto::ClientMsg;
use crate::desktop::transport::{Conn, Listener, own_uid};

/// The bus's socket in the session directory.
pub const SOCKET_NAME: &str = "bus.sock";
/// The lock taken while the broker starts or stops.
pub const LOCK_NAME: &str = "bus.lock";
/// The packets queued for one client at most (ADR-0166: 256).
pub const MAX_QUEUED: usize = 256;
/// How long the broker waits after its last client before it stops.
pub const IDLE_GRACE: Duration = Duration::from_secs(10);
/// The most clients at once.
pub const MAX_CLIENTS: usize = 1024;

enum Event {
    Connected(ClientId, Arc<Conn>, SyncSender<Vec<u8>>),
    Message(ClientId, ClientMsg),
    Gone(ClientId),
}

/// Run the broker in session directory `dir` until it is idle; the
/// process's exit code.
pub fn run(dir: &Path) -> i32 {
    let listener = match Listener::bind_named(dir, SOCKET_NAME) {
        Ok(l) => Arc::new(l),
        Err(e) => {
            log::warn!("[bus] cannot listen in {}: {e}", dir.display());
            return 1;
        }
    };
    let (tx, rx) = mpsc::channel();
    let accept = listener.clone();
    let accept_tx = tx.clone();
    let _ = std::thread::Builder::new().name("bus-accept".into()).spawn(move || accept_loop(&accept, accept_tx));
    drop(tx);
    serve(dir, rx);
    listener.shutdown();
    0
}

fn accept_loop(listener: &Listener, tx: Sender<Event>) {
    let mut next: ClientId = 0;
    let uid = own_uid();
    loop {
        let Ok(conn) = listener.accept() else { return };
        if conn.peer_uid().ok() != Some(uid) { continue; }
        next += 1;
        let id = next;
        let conn = Arc::new(conn);
        let (out_tx, out_rx) = mpsc::sync_channel::<Vec<u8>>(MAX_QUEUED);
        let writer = conn.clone();
        let _ = std::thread::Builder::new().name("bus-write".into()).spawn(move || {
            for packet in out_rx {
                if writer.send(&packet, None).is_err() { writer.shutdown(); return; }
            }
        });
        if tx.send(Event::Connected(id, conn.clone(), out_tx)).is_err() { return; }
        let reader_tx = tx.clone();
        let _ = std::thread::Builder::new().name("bus-read".into()).spawn(move || {
            loop {
                let msg = match conn.recv() {
                    Ok(Some((packet, None))) => ClientMsg::decode(&packet).ok(),
                    _ => None,
                };
                match msg {
                    Some(m) => if reader_tx.send(Event::Message(id, m)).is_err() { return; },
                    None => { let _ = reader_tx.send(Event::Gone(id)); return; }
                }
            }
        });
    }
}

struct Peer {
    conn: Arc<Conn>,
    out: SyncSender<Vec<u8>>,
}

fn serve(dir: &Path, rx: Receiver<Event>) {
    let mut broker = Broker::new();
    let mut peers: HashMap<ClientId, Peer> = HashMap::new();
    let mut idle_since = Some(Instant::now());
    loop {
        let event = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut fx = Effects::default();
        match event {
            Some(Event::Connected(id, conn, out)) => {
                if peers.len() >= MAX_CLIENTS { conn.shutdown(); continue; }
                broker.connect(id);
                peers.insert(id, Peer { conn, out });
            }
            Some(Event::Message(id, m)) => fx = broker.handle(id, m),
            Some(Event::Gone(id)) => {
                peers.remove(&id);
                fx = broker.gone(id);
            }
            None => broker.expire(Instant::now()),
        }
        deliver(&mut broker, &mut peers, fx);
        if peers.is_empty() {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE_GRACE && stop(dir, &rx) { return; }
        } else {
            idle_since = None;
        }
    }
}

/// Send what the broker wants sent; drop the clients it names, and those
/// whose queue is full.
fn deliver(broker: &mut Broker, peers: &mut HashMap<ClientId, Peer>, mut fx: Effects) {
    loop {
        let mut dropped = std::mem::take(&mut fx.drop);
        for (id, m) in fx.send.drain(..) {
            let Some(p) = peers.get(&id) else { continue };
            match p.out.try_send(m.encode()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => dropped.push(id),
            }
        }
        if dropped.is_empty() { return; }
        let mut more = Effects::default();
        for id in dropped {
            if let Some(p) = peers.remove(&id) {
                p.conn.shutdown();
                let gone = broker.gone(id);
                more.send.extend(gone.send);
            }
        }
        fx = more;
    }
}

/// Stop if no client is connecting: under the bus lock (a client
/// connecting holds it), with no event waiting, remove the socket.
fn stop(dir: &Path, rx: &Receiver<Event>) -> bool {
    // A session directory removed (a test's, a private session's) can take
    // no client again: stop at once.
    if !dir.is_dir() { return true; }
    let Ok(_lock) = super::client::BusLock::take(dir) else { return false };
    if let Ok(Event::Connected(_, conn, _)) = rx.try_recv() {
        // A client came after all: refuse it rather than lose it; it
        // starts a new broker.
        conn.shutdown();
        return false;
    }
    let _ = std::fs::remove_file(dir.join(SOCKET_NAME));
    let _ = std::fs::remove_file(dir.join(LOCK_NAME));
    true
}
