#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as sys;

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
use term_core::{Command, CommandSpec, Waker};

pub const SOCKET_ENV: &str = "TERM_SOCKET";
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// A command received over the socket; the main loop answers through `reply`.
pub struct Request {
    pub command: Command,
    pub reply: Sender<Result<(), String>>,
}

pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(
        dir: &Path,
        specs: Vec<CommandSpec>,
        requests: Sender<Request>,
        waker: Waker,
    ) -> io::Result<Server> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("term-{}.sock", std::process::id()));
        let listener = sys::listen(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let specs = Arc::new(specs);
        let accept_stop = stop.clone();
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if accept_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (specs, requests, waker) = (specs.clone(), requests.clone(), waker.clone());
                thread::spawn(move || serve(stream, &specs, &requests, &waker));
            }
        });
        Ok(Server {
            path,
            stop,
            thread: Some(thread),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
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

fn serve(stream: sys::Stream, specs: &[CommandSpec], requests: &Sender<Request>, waker: &Waker) {
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut out = stream;
    for line in BufReader::new(read_half).lines() {
        let Ok(line) = line else { return };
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
            .map(|s| json!({"name": s.name, "help": s.help}))
            .collect();
        return with_id(id, json!({"ok": true, "commands": list}));
    }
    if !specs.iter().any(|s| s.name == name) {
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
    let mut live = sys::live_sockets(dir);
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
