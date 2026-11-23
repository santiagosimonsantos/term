#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as sys;

use std::io::Read;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
#[cfg(unix)]
use signal_hook::iterator::{Handle as SignalHandle, Signals};
use term_core::{Command, CommandSpec, Waker};

pub const SOCKET_ENV: &str = "TERM_SOCKET";
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
struct Limits {
    max_line: usize,
    idle: Duration,
    max_conns: usize,
}

const LIMITS: Limits = Limits {
    max_line: 64 * 1024,
    idle: Duration::from_secs(30),
    max_conns: 16,
};

/// A command received over the socket; the main loop answers through `reply`.
pub struct Request {
    pub command: Command,
    pub reply: Sender<Result<(), String>>,
}

pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    signals: SignalWatcher,
}

struct SignalWatcher {
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    handle: SignalHandle,
    thread: Option<JoinHandle<()>>,
}

impl SignalWatcher {
    fn start(waker: Waker) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let mut signals =
                Signals::new([signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM])?;
            let handle = signals.handle();
            let requested = Arc::new(AtomicBool::new(false));
            let thread_requested = requested.clone();
            let thread = thread::spawn(move || {
                if signals.forever().next().is_some() {
                    thread_requested.store(true, Ordering::SeqCst);
                    waker.wake();
                }
            });
            Ok(Self {
                requested,
                handle,
                thread: Some(thread),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = waker;
            Ok(Self {
                requested: Arc::new(AtomicBool::new(false)),
                thread: None,
            })
        }
    }

    fn requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }
}

impl Drop for SignalWatcher {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.handle.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Server {
    pub fn start(
        dir: &Path,
        specs: Vec<CommandSpec>,
        requests: Sender<Request>,
        waker: Waker,
    ) -> io::Result<Server> {
        Self::start_with(dir, specs, requests, waker, LIMITS)
    }

    fn start_with(
        dir: &Path,
        specs: Vec<CommandSpec>,
        requests: Sender<Request>,
        waker: Waker,
        limits: Limits,
    ) -> io::Result<Server> {
        sys::prepare_dir(dir)?;
        let signals = SignalWatcher::start(waker.clone())?;
        let path = dir.join(format!("term-{}.sock", std::process::id()));
        let listener = sys::listen(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let specs = Arc::new(specs);
        let accept_stop = stop.clone();
        let conns = Arc::new(AtomicUsize::new(0));
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if accept_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                if conns.load(Ordering::SeqCst) >= limits.max_conns {
                    let _ = writeln!(stream, "{}", fail(None, "too many connections"));
                    continue;
                }
                conns.fetch_add(1, Ordering::SeqCst);
                let (specs, requests, waker) = (specs.clone(), requests.clone(), waker.clone());
                let conns = conns.clone();
                thread::spawn(move || {
                    serve(stream, &specs, &requests, &waker, limits);
                    conns.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(Server {
            path,
            stop,
            thread: Some(thread),
            signals,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    pub fn shutdown_requested(&self) -> bool {
        self.signals.requested()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = sys::connect(&self.path);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        sys::remove(&self.path);
    }
}

fn serve(
    stream: sys::Stream,
    specs: &[CommandSpec],
    requests: &Sender<Request>,
    waker: &Waker,
    limits: Limits,
) {
    let _ = stream.set_read_timeout(Some(limits.idle));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut out = stream;
    let mut reader = BufReader::new(read_half);
    loop {
        let mut buf = Vec::new();
        let n = reader
            .by_ref()
            .take(limits.max_line as u64 + 1)
            .read_until(b'\n', &mut buf);
        match n {
            Ok(0) | Err(_) => return,
            Ok(_) if buf.len() > limits.max_line => {
                let _ = writeln!(out, "{}", fail(None, "line too long"));
                return;
            }
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        if line.trim().is_empty() {
            continue;
        }
        let reply = handle(&line, specs, requests, waker);
        if writeln!(out, "{reply}").is_err() {
            return;
        }
    }
}

fn handle(line: &str, specs: &[CommandSpec], requests: &Sender<Request>, waker: &Waker) -> Value {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return fail(None, "invalid json");
    };
    let id = msg.get("id").cloned();
    let Some(name) = msg.get("cmd").and_then(Value::as_str) else {
        return fail(id, "missing cmd");
    };
    if name == "commands.list" {
        let list: Vec<Value> = specs
            .iter()
            .map(|s| {
                let display = if s.name.ends_with('.') {
                    format!("{}*", s.name)
                } else {
                    s.name.to_owned()
                };
                json!({"name": display, "help": s.help})
            })
            .collect();
        return with_id(id, json!({"ok": true, "commands": list}));
    }
    if !specs.iter().any(|s| spec_matches(s.name, name)) {
        return fail(id, &format!("unknown command: {name}"));
    }
    let mut args = Vec::new();
    match msg.get("args") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Some(s) = item.as_str() else {
                    return fail(id, "args must be strings");
                };
                args.push(s.to_owned());
            }
        }
        Some(_) => return fail(id, "args must be an array"),
    }
    let (tx, rx) = mpsc::channel();
    let request = Request {
        command: Command::new(name, args),
        reply: tx,
    };
    if requests.send(request).is_err() {
        return fail(id, "terminal is closing");
    }
    waker.wake();
    match rx.recv_timeout(REPLY_TIMEOUT) {
        Ok(Ok(())) => with_id(id, json!({"ok": true})),
        Ok(Err(e)) => fail(id, &e),
        Err(_) => fail(id, "no answer from terminal"),
    }
}

fn spec_matches(spec: &str, name: &str) -> bool {
    if let Some(prefix) = spec
        .strip_suffix('*')
        .filter(|p| !p.is_empty())
        .or_else(|| spec.ends_with('.').then_some(spec))
    {
        name.len() > prefix.len() && name.starts_with(prefix)
    } else {
        spec == name
    }
}

fn with_id(id: Option<Value>, mut body: Value) -> Value {
    if let (Some(id), Some(map)) = (id, body.as_object_mut()) {
        map.insert("id".into(), id);
    }
    body
}

fn fail(id: Option<Value>, error: &str) -> Value {
    with_id(id, json!({"ok": false, "error": error}))
}

/// `~/.local/state/term` on Linux, `~/Library/Application Support/term` on macOS.
pub fn default_state_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Application Support/term"))
    } else {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/state"));
        Some(state.join("term"))
    }
}

/// `socket` > `TERM_SOCKET` > the only live instance in `dir`.
pub fn resolve_socket(socket: Option<&Path>, dir: &Path) -> Result<PathBuf, String> {
    if let Some(p) = socket {
        return Ok(p.to_owned());
    }
    if let Some(p) = std::env::var_os(SOCKET_ENV).filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let mut live: Vec<PathBuf> = sys::candidate_sockets(dir)
        .into_iter()
        .filter(|p| {
            Client::connect(p)
                .and_then(|mut c| c.list().map_err(io::Error::other))
                .is_ok()
        })
        .collect();
    match live.len() {
        0 => Err(format!("no running terminal in {}", dir.display())),
        1 => Ok(live.remove(0)),
        n => Err(format!("{n} terminals running; choose one with --socket")),
    }
}

pub fn socket_mode(path: &Path) -> io::Result<u32> {
    sys::mode(path)
}

pub struct Client {
    stream: sys::Stream,
    next_id: u64,
}

impl Client {
    pub fn connect(path: &Path) -> io::Result<Client> {
        let stream = sys::connect(path)?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT * 2))?;
        Ok(Client { stream, next_id: 1 })
    }

    pub fn run(&mut self, name: &str, args: &[String]) -> Result<(), String> {
        self.call(json!({"cmd": name, "args": args})).map(|_| ())
    }

    pub fn list(&mut self) -> Result<Vec<(String, String)>, String> {
        let reply = self.call(json!({"cmd": "commands.list"}))?;
        let items = reply["commands"].as_array().ok_or("bad reply")?;
        Ok(items
            .iter()
            .map(|c| {
                let text = |k| c[k].as_str().unwrap_or("").to_owned();
                (text("name"), text("help"))
            })
            .collect())
    }

    fn call(&mut self, mut msg: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        msg["id"] = json!(id);
        writeln!(self.stream, "{msg}").map_err(|e| e.to_string())?;
        let mut line = String::new();
        let mut reader = BufReader::new(&self.stream);
        reader.read_line(&mut line).map_err(|e| e.to_string())?;
        let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        if reply["id"] != json!(id) {
            return Err("reply id mismatch".into());
        }
        if reply["ok"] == json!(true) {
            Ok(reply)
        } else {
            Err(reply["error"]
                .as_str()
                .unwrap_or("unknown error")
                .to_owned())
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("term-ipc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn specs() -> Vec<CommandSpec> {
        vec![CommandSpec {
            name: "theme.set",
            help: "Set the theme",
        }]
    }

    fn start(dir: &Path) -> (Server, Receiver<Request>, Arc<AtomicUsize>) {
        let (tx, rx) = mpsc::channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let waker = Waker::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        (Server::start(dir, specs(), tx, waker).unwrap(), rx, wakes)
    }

    #[test]
    fn round_trip_unknown_and_broken_json() {
        let dir = tmp("rt");
        let (server, rx, wakes) = start(&dir);
        let loop_thread = thread::spawn(move || {
            while let Ok(r) = rx.recv() {
                let ok = r.command.args == ["papel"];
                let _ = r
                    .reply
                    .send(if ok { Ok(()) } else { Err("bad theme".into()) });
            }
        });
        let path = server.socket_path().to_owned();
        let mut client = Client::connect(&path).unwrap();

        client.run("theme.set", &["papel".into()]).unwrap();
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            client.run("theme.set", &["x".into()]),
            Err("bad theme".into())
        );
        let err = client.run("nope.nothing", &[]).unwrap_err();
        assert!(err.contains("unknown command"), "{err}");
        assert_eq!(
            client.list().unwrap(),
            [("theme.set".to_owned(), "Set the theme".to_owned())]
        );

        let mut raw = sys::connect(&path).unwrap();
        writeln!(raw, "{{not json").unwrap();
        let mut line = String::new();
        BufReader::new(&raw).read_line(&mut line).unwrap();
        assert!(line.contains("\"ok\":false"), "{line}");
        client.run("theme.set", &["papel".into()]).unwrap();

        drop(client);
        drop(raw);
        drop(server);
        loop_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn start_limited(dir: &Path, limits: Limits) -> (Server, Receiver<Request>) {
        let (tx, rx) = mpsc::channel();
        let server = Server::start_with(dir, specs(), tx, Waker::new(|| {}), limits).unwrap();
        (server, rx)
    }

    #[test]
    fn prefix_specs_accept_matching_commands_and_reject_empty_action() {
        let dir = tmp("prefix");
        let specs = vec![
            CommandSpec {
                name: "lua.*",
                help: "Lua commands",
            },
            CommandSpec {
                name: "ext.",
                help: "Extension commands",
            },
        ];
        let (tx, rx) = mpsc::channel();
        let server = Server::start(&dir, specs, tx, Waker::new(|| {})).unwrap();
        let loop_thread = thread::spawn(move || {
            while let Ok(r) = rx.recv() {
                let ok = r.command.name == "lua.hola" || r.command.name == "ext.run";
                let _ = r.reply.send(if ok { Ok(()) } else { Err("bad".into()) });
            }
        });
        let mut client = Client::connect(server.socket_path()).unwrap();

        client.run("lua.hola", &["x".into()]).unwrap();
        client.run("ext.run", &[]).unwrap();
        assert!(client.run("lua.", &[]).is_err());
        assert!(client.run("ext.", &[]).is_err());
        assert!(client.run("luax.hola", &[]).is_err());
        assert_eq!(
            client.list().unwrap(),
            [
                ("lua.*".to_owned(), "Lua commands".to_owned()),
                ("ext.*".to_owned(), "Extension commands".to_owned()),
            ]
        );

        drop(client);
        drop(server);
        loop_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_line_is_rejected() {
        let dir = tmp("big");
        let limits = Limits {
            max_line: 64,
            ..LIMITS
        };
        let (server, _rx) = start_limited(&dir, limits);
        let mut raw = sys::connect(server.socket_path()).unwrap();
        raw.write_all(&[b'a'; 200]).unwrap();
        let mut line = String::new();
        BufReader::new(&raw).read_line(&mut line).unwrap();
        assert!(line.contains("line too long"), "{line}");
        line.clear();
        assert_eq!(BufReader::new(&raw).read_line(&mut line).unwrap(), 0);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn silent_client_is_closed() {
        let dir = tmp("idle");
        let limits = Limits {
            idle: Duration::from_millis(100),
            ..LIMITS
        };
        let (server, _rx) = start_limited(&dir, limits);
        let raw = sys::connect(server.socket_path()).unwrap();
        let mut line = String::new();
        assert_eq!(BufReader::new(&raw).read_line(&mut line).unwrap(), 0);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connection_over_the_limit_is_rejected() {
        let dir = tmp("conns");
        let limits = Limits {
            max_conns: 2,
            ..LIMITS
        };
        let (server, _rx) = start_limited(&dir, limits);
        let held: Vec<_> = (0..2)
            .map(|_| sys::connect(server.socket_path()).unwrap())
            .collect();
        let extra = sys::connect(server.socket_path()).unwrap();
        let mut line = String::new();
        BufReader::new(&extra).read_line(&mut line).unwrap();
        assert!(line.contains("too many connections"), "{line}");
        drop(held);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_state_dir_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("open");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (tx, _rx) = mpsc::channel();
        assert!(Server::start(&dir, specs(), tx, Waker::new(|| {})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn foreign_file_at_socket_path_is_kept() {
        let dir = tmp("file");
        let (server, _rx, _w) = start(&dir);
        let path = server.socket_path().to_owned();
        drop(server);
        std::fs::write(&path, "x").unwrap();
        let (tx, _rx) = mpsc::channel();
        assert!(Server::start(&dir, specs(), tx, Waker::new(|| {})).is_err());
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_limit_is_exact() {
        let dir = tmp("edge");
        let limits = Limits {
            max_line: 64,
            ..LIMITS
        };
        let (server, _rx) = start_limited(&dir, limits);
        let ask = |content: usize| {
            let mut raw = sys::connect(server.socket_path()).unwrap();
            let mut msg = vec![b' '; content];
            msg.push(b'\n');
            raw.write_all(&msg).unwrap();
            raw.write_all(b"{\"cmd\":\"commands.list\"}\n").unwrap();
            let mut line = String::new();
            BufReader::new(&raw).read_line(&mut line).unwrap();
            line
        };
        assert!(ask(63).contains("\"ok\":true"));
        assert!(ask(64).contains("line too long"));
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_socket_blocks_and_dead_one_is_replaced() {
        let dir = tmp("dead");
        let (server, _rx, _w) = start(&dir);
        let path = server.socket_path().to_owned();
        let err = sys::listen(&path).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        drop(server);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match sys::connect(&path) {
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => break,
                Err(err) => panic!("unexpected error probing stale socket: {err}"),
                Ok(stream) => drop(stream),
            }
            assert!(
                Instant::now() < deadline,
                "stale socket kept accepting connections"
            );
            thread::yield_now();
        }
        let (server, _rx, _w) = start(&dir);
        assert!(Client::connect(server.socket_path()).is_ok());
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_dir_is_created_private_and_symlink_refused() {
        let base = tmp("dirs");
        let dir = base.join("a/b");
        let (tx, _rx) = mpsc::channel();
        let server = Server::start(&dir, specs(), tx, Waker::new(|| {})).unwrap();
        assert_eq!(sys::mode(&dir).unwrap(), 0o700);
        drop(server);
        let link = base.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let (tx, _rx) = mpsc::channel();
        assert!(Server::start(&link, specs(), tx, Waker::new(|| {})).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_ignores_dead_and_garbage_sockets() {
        if std::env::var_os(SOCKET_ENV).is_some() {
            return;
        }
        let dir = tmp("garbage");
        sys::prepare_dir(&dir).unwrap();
        drop(std::os::unix::net::UnixListener::bind(dir.join("term-1.sock")).unwrap());
        let junk = std::os::unix::net::UnixListener::bind(dir.join("term-2.sock")).unwrap();
        let t = thread::spawn(move || {
            if let Ok((mut s, _)) = junk.accept() {
                let _ = s.write_all(b"garbage\n");
            }
        });
        assert!(resolve_socket(None, &dir).is_err());
        t.join().unwrap();
        let (server, _rx, _w) = start(&dir);
        assert_eq!(resolve_socket(None, &dir).unwrap(), server.socket_path());
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_is_private_and_removed_on_drop() {
        let dir = tmp("perm");
        let (server, _rx, _w) = start(&dir);
        let path = server.socket_path().to_owned();
        assert_eq!(socket_mode(&path).unwrap(), 0o600);
        drop(server);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signal_child() {
        let Ok(dir) = std::env::var("TERM_IPC_SIGNAL_CHILD") else {
            return;
        };
        let (tx, _rx) = mpsc::channel();
        let server = Server::start(Path::new(&dir), specs(), tx, Waker::new(|| {})).unwrap();
        while !server.shutdown_requested() {
            thread::sleep(Duration::from_millis(10));
        }
        drop(server);
    }

    #[test]
    fn sigterm_stops_server_and_removes_socket() {
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let dir = tmp("signal");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::signal_child", "--nocapture"])
            .env("TERM_IPC_SIGNAL_CHILD", &dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let path = Path::new(&dir).join(format!("term-{}.sock", child.id()));
        let startup_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if path.exists() {
                break;
            }
            if let Some(status) = child.try_wait().unwrap() {
                panic!("signal child exited before creating socket: {status}");
            }
            if Instant::now() >= startup_deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("signal child did not create socket");
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);

        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child did not stop after SIGTERM");
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_the_only_live_socket() {
        let dir = tmp("res");
        let (server, _rx, _w) = start(&dir);
        if std::env::var_os(SOCKET_ENV).is_none() {
            assert_eq!(resolve_socket(None, &dir).unwrap(), server.socket_path());
        }
        drop(server);
        assert!(resolve_socket(Some(Path::new("/x")), &dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
