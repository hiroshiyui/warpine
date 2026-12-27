// SPDX-License-Identifier: GPL-3.0-or-later

//! The input service's process (ADR-0215): `warpine --input-service`, its
//! standard input the link to its launcher. It is given the desktop's link
//! and each engine's stream over that link, opens nothing itself, and sees
//! everything that is typed into text fields. So it may reach no file, no
//! network and no other process (`sandbox::confine_to_links`), and it never
//! logs what is typed.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::Instant;

use super::rules::{Core, Do, ANSWER_LIMIT};
use super::proto::{frame, EngineMsg, Frames, LaunchMsg, Request, VERSION};
use crate::desktop::transport::Conn;

/// `warpine --input-service`.
pub const SERVICE_SWITCH: &str = "--input-service";
/// How many messages wait for the main loop before their readers do.
const EVENTS: usize = 64;
/// Why an engine ends that did nothing wrong.
const LET_GO: &str = "another follows";

enum Event {
    Desktop(Request),
    /// The `n`-th engine's.
    Engine(u32, EngineMsg),
    EngineFailed(u32, &'static str),
    NewEngine(UnixStream),
    /// The launcher lets it go.
    DropEngine,
    /// The desktop's link or the launcher's ended, or broke its rules.
    Over,
}

/// Serve until the desktop or the launcher goes; the process's exit code.
pub fn run(launcher: Conn) -> i32 {
    let desktop = match launcher.recv() {
        Ok(Some((packet, Some(fd)))) if LaunchMsg::decode(&packet) == Ok(LaunchMsg::Desktop) => Arc::new(Conn::from_fd(fd)),
        _ => return 1,
    };
    let launcher = Arc::new(launcher);
    let (tx, rx) = sync_channel(EVENTS);
    let started = spawn("input-desktop", { let (link, tx) = (desktop.clone(), tx.clone()); move || read_desktop(&link, &tx) })
        && spawn("input-launcher", { let (link, tx) = (launcher.clone(), tx.clone()); move || read_launcher(&link, &tx) });
    if !started { return 1; }
    let mut engine = None;
    serve(&desktop, &launcher, &mut engine, &tx, &rx);
    // The links end, whoever still reads them.
    desktop.shutdown();
    launcher.shutdown();
    if let Some(stream) = engine { let _ = UnixStream::shutdown(&stream, Shutdown::Both); }
    0
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new().name(name.into()).spawn(body).map_err(|e| log::error!("[input] no thread {name}: {e}")).is_ok()
}

fn read_desktop(link: &Conn, tx: &SyncSender<Event>) {
    while let Ok(Some((packet, None))) = link.recv() {
        let Ok(request) = Request::decode(&packet) else { break };
        if tx.send(Event::Desktop(request)).is_err() { return; }
    }
    let _ = tx.send(Event::Over);
}

fn read_launcher(link: &Conn, tx: &SyncSender<Event>) {
    while let Ok(Some((packet, fd))) = link.recv() {
        let event = match (LaunchMsg::decode(&packet), fd) {
            (Ok(LaunchMsg::Engine), Some(fd)) => Event::NewEngine(fd.into()),
            (Ok(LaunchMsg::Drop), None) => Event::DropEngine,
            _ => break,
        };
        if tx.send(event).is_err() { return; }
    }
    let _ = tx.send(Event::Over);
}

fn read_engine(n: u32, mut stream: UnixStream, tx: &SyncSender<Event>) {
    let (mut frames, mut buffer) = (Frames::default(), [0; 4096]);
    let why = 'stream: loop {
        match stream.read(&mut buffer) {
            Ok(0) => break "it ended",
            Ok(got) => frames.push(&buffer[..got]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break "its stream broke",
        }
        loop {
            match frames.take().and_then(|f| f.map(|f| EngineMsg::decode(&f)).transpose()) {
                Ok(Some(message)) => if tx.send(Event::Engine(n, message)).is_err() { return },
                Ok(None) => break,
                Err(bad) => {
                    log::warn!("[input] the engine sent {bad}");
                    break 'stream "it sent no message";
                }
            }
        }
    };
    let _ = tx.send(Event::EngineFailed(n, why));
}

fn serve(desktop: &Conn, launcher: &Conn, engine: &mut Option<UnixStream>, tx: &SyncSender<Event>, rx: &Receiver<Event>) {
    let mut core = Core::default();
    let mut number = 0u32;
    loop {
        let event = match core.due() {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        // An engine that is late is given up whatever else comes, and first:
        // what comes may be the next one.
        let late = core.tick(now);
        if !carry_out(&mut core, late, desktop, launcher, engine, None) { return; }
        let todo = match event {
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            Err(RecvTimeoutError::Disconnected) | Ok(Event::Over) => return,
            // The desktop runs another version of Warpine than this.
            Ok(Event::Desktop(Request::Hello { version })) if version != VERSION => {
                log::error!("[input] the desktop speaks version {version}, not {VERSION}");
                return;
            }
            Ok(Event::Desktop(request)) => core.request(request, now),
            Ok(Event::Engine(n, message)) if n == number => core.answered(message, now),
            Ok(Event::EngineFailed(n, why)) if n == number => core.engine_failed(why),
            Ok(Event::Engine(..) | Event::EngineFailed(..)) => Vec::new(),
            Ok(Event::DropEngine) => core.engine_failed(LET_GO),
            Ok(Event::NewEngine(stream)) => {
                number = number.wrapping_add(1);
                let ours = stream.set_write_timeout(Some(ANSWER_LIMIT)).and_then(|()| stream.try_clone());
                let reads = ours.is_ok_and(|s| { let tx = tx.clone(); spawn("input-engine", move || read_engine(number, s, &tx)) });
                let mut todo = core.engine_started(now);
                // After what is done about the one before.
                carry_out(&mut core, std::mem::take(&mut todo), desktop, launcher, engine, Some(stream));
                if reads { Vec::new() } else { core.engine_failed("nothing reads it") }
            }
        };
        if !carry_out(&mut core, todo, desktop, launcher, engine, None) { return; }
    }
}

/// Do `todo`; false when the desktop or the launcher is gone. `next` is the
/// engine that follows the one `todo` may give up.
fn carry_out(core: &mut Core, todo: Vec<Do>, desktop: &Conn, launcher: &Conn, engine: &mut Option<UnixStream>,
             mut next: Option<UnixStream>) -> bool {
    let mut todo = std::collections::VecDeque::from(todo);
    while let Some(what) = todo.pop_front() {
        match what {
            Do::Desktop(message) => if desktop.send(&message.encode(), None).is_err() { return false },
            Do::Engine(request) => {
                if let Some(stream) = next.take() { *engine = Some(stream); }
                let sent = engine.as_mut().is_some_and(|e| e.write_all(&frame(&request.encode())).is_ok());
                if !sent { todo.extend(core.engine_failed("it does not read")); }
            }
            Do::EngineLost(why) => {
                if why == LET_GO { log::info!("[input] the engine is given up: {why}"); } else { log::warn!("[input] the engine is given up: {why}"); }
                // Its reader ends with it.
                if let Some(stream) = engine.take() { let _ = stream.shutdown(Shutdown::Both); }
                // The one that follows was started by the launcher already.
                if next.is_none() && launcher.send(&LaunchMsg::EngineLost.encode(), None).is_err() { return false; }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::proto::{Answer, Field, Key, ServiceMsg};
    use super::*;
    use std::os::fd::{AsFd, OwnedFd};
    use std::thread::JoinHandle;

    /// A service on a thread, with the desktop's and the launcher's ends.
    struct Bench { desktop: Conn, launcher: Conn, service: JoinHandle<i32> }

    fn bench() -> Bench {
        let ((desktop, theirs), (launcher, link)) = (Conn::pair().unwrap(), Conn::pair().unwrap());
        launcher.send(&LaunchMsg::Desktop.encode(), Some(theirs.as_fd())).unwrap();
        Bench { desktop, launcher, service: std::thread::spawn(move || run(link)) }
    }

    impl Bench {
        /// Give it an engine; our end of the engine's stream, greeted.
        fn engine(&self) -> UnixStream {
            let (ours, theirs) = UnixStream::pair().unwrap();
            self.launcher.send(&LaunchMsg::Engine.encode(), Some(OwnedFd::from(theirs).as_fd())).unwrap();
            assert_eq!(read(&ours), Request::Hello { version: VERSION });
            write(&ours, &EngineMsg::Hello { version: VERSION, labels: "1ㄅ".into() });
            assert_eq!(self.told(), ServiceMsg::Engine { ready: true, labels: "1ㄅ".into() });
            ours
        }

        fn ask(&self, r: Request) { self.desktop.send(&r.encode(), None).unwrap(); }
        fn told(&self) -> ServiceMsg { ServiceMsg::decode(&self.desktop.recv().unwrap().unwrap().0).unwrap() }
    }

    #[test]
    fn it_serves_no_desktop_of_another_version() {
        let b = bench();
        b.ask(Request::Hello { version: VERSION + 1 });
        assert_eq!(b.service.join().unwrap(), 0);
    }

    fn read(mut s: &UnixStream) -> Request {
        let mut n = [0; 4];
        s.read_exact(&mut n).unwrap();
        let mut m = vec![0; u32::from_le_bytes(n) as usize];
        s.read_exact(&mut m).unwrap();
        Request::decode(&m).unwrap()
    }

    fn write(mut s: &UnixStream, m: &EngineMsg) { s.write_all(&frame(&m.encode())).unwrap(); }

    fn key(seq: u32) -> Request { Request::Key { seq, key: Key { ch: 97, ..Key::default() } } }
    fn passed(seq: u32) -> ServiceMsg { ServiceMsg::Answer { seq, answer: Answer::default() } }

    #[test]
    fn a_key_goes_to_the_engine_and_its_answer_back() {
        let b = bench();
        b.ask(key(1));
        assert_eq!(b.told(), passed(1), "no engine yet");
        let e = b.engine();
        b.ask(Request::Focus { seq: 2, field: Some(Field::Text) });
        b.ask(key(3));
        assert_eq!(read(&e), Request::Focus { seq: 1, field: Some(Field::Text) });
        write(&e, &EngineMsg::Answer { seq: 1, answer: Answer::default() });
        assert_eq!(b.told(), passed(2));
        assert!(matches!(read(&e), Request::Key { seq: 2, .. }));
        let answer = Answer { taken: true, commit: "あ".into(), ..Answer::default() };
        write(&e, &EngineMsg::Answer { seq: 2, answer: answer.clone() });
        assert_eq!(b.told(), ServiceMsg::Answer { seq: 3, answer });
        // The desktop goes: so does the service, and the engine's stream ends.
        drop(b.desktop);
        assert_eq!(b.service.join().unwrap(), 0);
        assert_eq!((&e).read(&mut [0; 1]).unwrap(), 0);
    }

    /// One that ends, one that talks nonsense and one that hangs: the key
    /// goes on to the program, the launcher is told, and the next one serves.
    #[test]
    fn an_engine_that_fails_is_replaced() {
        let b = bench();
        b.ask(Request::Focus { seq: 0, field: Some(Field::Text) });
        assert_eq!(b.told(), passed(0));
        for (n, fail) in [|e: UnixStream| drop(e), |mut e: UnixStream| e.write_all(&frame(b"nonsense")).unwrap(),
                          |e: UnixStream| assert_eq!((&e).read(&mut [0; 64]).unwrap(), 0)].into_iter().enumerate() {
            let n = n as u32 + 1;
            let e = b.engine();
            assert!(matches!(read(&e), Request::Focus { .. }), "the field it came to");
            write(&e, &EngineMsg::Answer { seq: 2 * n - 1, answer: Answer::default() });
            b.ask(key(n));
            assert!(matches!(read(&e), Request::Key { .. }));
            fail(e);
            assert_eq!(b.told(), ServiceMsg::Engine { ready: false, labels: String::new() });
            assert_eq!(b.told(), passed(n));
            assert_eq!(b.launcher.recv().unwrap().unwrap().0, LaunchMsg::EngineLost.encode());
        }
    }

    /// The user goes to another engine: this one's stream ends, and the
    /// launcher hears of it once, as of any that ends.
    #[test]
    fn an_engine_is_let_go() {
        let b = bench();
        let e = b.engine();
        b.launcher.send(&LaunchMsg::Drop.encode(), None).unwrap();
        assert_eq!(b.told(), ServiceMsg::Engine { ready: false, labels: String::new() });
        assert_eq!((&e).read(&mut [0; 1]).unwrap(), 0);
        assert_eq!(b.launcher.recv().unwrap().unwrap().0, LaunchMsg::EngineLost.encode());
        // Without one there is nothing to say.
        b.launcher.send(&LaunchMsg::Drop.encode(), None).unwrap();
        b.engine();
    }

    #[test]
    fn it_ends_with_its_launcher() {
        let b = bench();
        let _engine = b.engine();
        drop(b.launcher);
        assert_eq!(b.service.join().unwrap(), 0);
        assert!(b.desktop.recv().unwrap().is_none());
        let (ours, link) = Conn::pair().unwrap();
        ours.send(&LaunchMsg::Engine.encode(), None).unwrap();
        assert_eq!(run(link), 1, "the desktop's link comes first");
    }
}
