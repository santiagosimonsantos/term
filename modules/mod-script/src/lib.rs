use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, MultiValue, Table, VmState};
use serde_json::Value;
use term_core::{
    BusEvent, Command, Component, Ctx, Effect, KeyChord, Module, ModuleRegistry, Waker,
};

const PREFIX: &str = "lua.";
const SYNC: &str = "app.sync";
const BUDGET: Duration = Duration::from_millis(50);
const MEM_LIMIT: usize = 256 * 1024 * 1024;
const JOIN_WAIT: Duration = Duration::from_millis(200);
const ABORT_NONE: u8 = 0;
const ABORT_TIMEOUT: u8 = 1;
const ABORT_MEMORY: u8 = 2;

/// Runs `init.lua` in its own thread; the draw thread only queues jobs and drains effects.
pub struct ScriptModule {
    init: PathBuf,
    worker: Option<Worker>,
}

impl ScriptModule {
    pub fn new(init: PathBuf) -> ScriptModule {
        ScriptModule { init, worker: None }
    }
}

struct Worker {
    jobs: Option<Sender<Job>>,
    stop: Arc<AtomicBool>,
    done: Receiver<()>,
    shared: Arc<Mutex<Shared>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.jobs.take();
        let exited = matches!(
            self.done.recv_timeout(JOIN_WAIT),
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected)
        );
        if exited && let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
struct Shared {
    effects: Vec<Effect>,
    loaded: bool,
    commands: HashMap<String, String>,
    events: HashSet<String>,
}

struct Budget {
    deadline: Mutex<Instant>,
    aborted: AtomicU8,
    stop: Arc<AtomicBool>,
}

impl Budget {
    fn new(stop: Arc<AtomicBool>) -> Budget {
        Budget {
            deadline: Mutex::new(Instant::now() + BUDGET),
            aborted: AtomicU8::new(ABORT_NONE),
            stop,
        }
    }

    fn reset(&self) {
        *self.deadline.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now() + BUDGET;
        self.aborted.store(ABORT_NONE, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn aborted(&self) -> bool {
        self.aborted.load(Ordering::Relaxed) != ABORT_NONE
    }

    fn abort_memory(&self) -> mlua::Error {
        self.aborted.store(ABORT_MEMORY, Ordering::Relaxed);
        mlua::Error::MemoryError("memory limit exceeded (256 MiB)".into())
    }

    fn check(&self) -> mlua::Result<()> {
        if self.stopped() {
            self.aborted.store(ABORT_TIMEOUT, Ordering::Relaxed);
            return Err(mlua::Error::runtime("script reloaded"));
        }
        match self.aborted.load(Ordering::Relaxed) {
            ABORT_MEMORY => return Err(self.abort_memory()),
            ABORT_TIMEOUT => return Err(mlua::Error::runtime("took longer than 50 ms")),
            _ => {}
        }
        let deadline = *self.deadline.lock().unwrap_or_else(PoisonError::into_inner);
        if Instant::now() >= deadline {
            self.aborted.store(ABORT_TIMEOUT, Ordering::Relaxed);
            return Err(mlua::Error::runtime("took longer than 50 ms"));
        }
        Ok(())
    }
}

enum Job {
    Command(String, Vec<String>),
    Event(BusEvent),
}

struct DoneSignal(Sender<()>);

impl Drop for DoneSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Module for ScriptModule {
    fn name(&self) -> &'static str {
        "script"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.command_prefix(PREFIX);
        reg.subscribe("*");
    }

    fn create(&mut self, _: &str, _: &Value, _: &mut Ctx) -> Option<Box<dyn Component>> {
        None
    }

    fn command(&mut self, cmd: &Command, _: &mut Ctx) -> Result<(), String> {
        let unknown = || format!("unknown command {}", cmd.name);
        let worker = self.worker.as_ref().ok_or_else(unknown)?;
        let name = cmd.name.strip_prefix(PREFIX).ok_or_else(unknown)?;
        {
            let shared = lock(&worker.shared);
            if shared.loaded && !shared.commands.contains_key(name) {
                let mut known: Vec<_> = shared
                    .commands
                    .iter()
                    .map(|(n, h)| format!("{PREFIX}{n} ({h})"))
                    .collect();
                known.sort();
                return Err(format!(
                    "{}; init.lua defines: {}",
                    unknown(),
                    known.join(", ")
                ));
            }
        }
        worker
            .jobs
            .as_ref()
            .ok_or_else(|| "lua worker stopped".to_owned())?
            .send(Job::Command(name.to_owned(), cmd.args.clone()))
            .map_err(|_| "lua worker stopped".to_owned())
    }

    fn on_bus(&mut self, ev: &BusEvent, cx: &mut Ctx) {
        let Some(worker) = &self.worker else {
            return;
        };
        if ev.name == SYNC {
            let effects = std::mem::take(&mut lock(&worker.shared).effects);
            for e in effects {
                cx.effect(e);
            }
        } else {
            let shared = lock(&worker.shared);
            if (!shared.loaded || shared.events.contains(&ev.name))
                && let Some(jobs) = &worker.jobs
            {
                let _ = jobs.send(Job::Event(ev.clone()));
            }
        }
    }

    fn start(&mut self, _: &Value, cx: &mut Ctx) {
        self.worker = None;
        if !self.init.is_file() {
            return;
        }
        let (jobs, rx) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (init, s, st, waker) = (self.init.clone(), shared.clone(), stop.clone(), cx.waker());
        let spawned = std::thread::Builder::new()
            .name("lua".into())
            .spawn(move || {
                let _done = DoneSignal(done_tx);
                run(&init, &rx, s, st, waker);
            });
        match spawned {
            Ok(handle) => {
                self.worker = Some(Worker {
                    jobs: Some(jobs),
                    stop,
                    done,
                    shared,
                    handle: Some(handle),
                })
            }
            Err(e) => eprintln!("mod-script: cannot start lua thread: {e}"),
        }
    }
}

fn run(
    init: &Path,
    jobs: &Receiver<Job>,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    waker: Waker,
) {
    let mut vm = match Vm::new(shared.clone(), stop.clone(), waker.clone(), false) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("mod-script: {e}");
            lock(&shared).loaded = true;
            return;
        }
    };
    vm.load(init);
    for job in jobs {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match job {
            Job::Command(name, args) => vm.command(&name, args),
            Job::Event(ev) => vm.event(&ev),
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if vm.discard {
            let notified = vm.notified;
            drop(vm);
            vm = match Vm::new(shared.clone(), stop.clone(), waker.clone(), notified) {
                Ok(mut fresh) => {
                    fresh.load(init);
                    fresh
                }
                Err(e) => {
                    eprintln!("mod-script: {e}");
                    return;
                }
            };
        }
    }
}

struct Vm {
    lua: Lua,
    commands: Table,
    events: Table,
    shared: Arc<Mutex<Shared>>,
    budget: Arc<Budget>,
    waker: Waker,
    notified: bool,
    discard: bool,
}

fn bad(what: &str, s: &str) -> mlua::Error {
    mlua::Error::runtime(format!("bad {what} {s:?}"))
}

impl Vm {
    fn new(
        shared: Arc<Mutex<Shared>>,
        stop: Arc<AtomicBool>,
        waker: Waker,
        notified: bool,
    ) -> mlua::Result<Vm> {
        let lua = Lua::new();
        lua.set_memory_limit(MEM_LIMIT)?;
        let budget = Arc::new(Budget::new(stop));
        let b = budget.clone();
        lua.set_global_hook(
            HookTriggers::new().every_nth_instruction(1000),
            move |_, _| {
                b.check()?;
                Ok(VmState::Continue)
            },
        )?;
        wrap_protected(&lua, &budget)?;

        let commands = lua.create_table()?;
        let events = lua.create_table()?;
        let term = lua.create_table()?;

        let (c, s) = (commands.clone(), shared.clone());
        term.set(
            "command",
            lua.create_function(
                move |_, (name, help, f): (String, Option<String>, Function)| {
                    if name.is_empty() || name.chars().any(char::is_whitespace) {
                        return Err(bad("command name", &name));
                    }
                    c.set(name.as_str(), f)?;
                    lock(&s).commands.insert(name, help.unwrap_or_default());
                    Ok(())
                },
            )?,
        )?;

        let (ev, s) = (events.clone(), shared.clone());
        term.set(
            "on",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                let list = match ev.get::<Option<Table>>(name.as_str())? {
                    Some(list) => list,
                    None => {
                        let list = lua.create_table()?;
                        ev.set(name.as_str(), &list)?;
                        list
                    }
                };
                list.push(f)?;
                lock(&s).events.insert(name);
                Ok(())
            })?,
        )?;

        let s = shared.clone();
        term.set(
            "run",
            lua.create_function(move |_, line: String| {
                let cmd = Command::parse(&line).ok_or_else(|| bad("command", &line))?;
                lock(&s).effects.push(Effect::Run(cmd));
                Ok(())
            })?,
        )?;

        let s = shared.clone();
        term.set(
            "key",
            lua.create_function(move |_, (chord, line): (String, String)| {
                let k = KeyChord::parse(&chord).ok_or_else(|| bad("chord", &chord))?;
                let cmd = Command::parse(&line).ok_or_else(|| bad("command", &line))?;
                lock(&s).effects.push(Effect::BindKey(k, cmd));
                Ok(())
            })?,
        )?;

        let s = shared.clone();
        term.set(
            "notify",
            lua.create_function(move |_, (title, body): (String, Option<String>)| {
                lock(&s).effects.push(Effect::Notify {
                    title,
                    body: body.unwrap_or_default(),
                    slot: None,
                });
                Ok(())
            })?,
        )?;

        lua.globals().set("term", term)?;
        Ok(Vm {
            lua,
            commands,
            events,
            shared,
            budget,
            waker,
            notified,
            discard: false,
        })
    }

    fn load(&mut self, init: &Path) {
        match std::fs::read_to_string(init) {
            Ok(src) => self.enter("init.lua", |lua| lua.load(src).set_name("@init.lua").exec()),
            Err(e) => self.fail("init.lua", &e.to_string()),
        }
        lock(&self.shared).loaded = true;
        self.flush();
    }

    fn command(&mut self, name: &str, args: Vec<String>) {
        let f = self.commands.get::<Option<Function>>(name).ok().flatten();
        match f {
            Some(f) => self.enter(&format!("{PREFIX}{name}"), |lua| {
                f.call::<()>(lua.create_sequence_from(args)?)
            }),
            None => self.fail(&format!("{PREFIX}{name}"), "unknown command"),
        }
        self.flush();
    }

    fn event(&mut self, ev: &BusEvent) {
        let handlers: Vec<Function> = self
            .events
            .get::<Option<Table>>(ev.name.as_str())
            .ok()
            .flatten()
            .map(|t| t.sequence_values().filter_map(Result::ok).collect())
            .unwrap_or_default();
        for f in handlers {
            if self.budget.stopped() {
                break;
            }
            self.enter(&ev.name, |lua| f.call::<()>(to_lua(lua, &ev.payload)?));
        }
        self.flush();
    }

    fn enter(&mut self, what: &str, f: impl FnOnce(&Lua) -> mlua::Result<()>) {
        self.budget.reset();
        match f(&self.lua) {
            Ok(()) if self.budget.aborted() => {
                if !self.budget.stopped() {
                    let msg = match self.budget.aborted.load(Ordering::Relaxed) {
                        ABORT_MEMORY => "memory limit exceeded (256 MiB)",
                        _ => "took longer than 50 ms",
                    };
                    self.fail(what, msg);
                    self.discard = true;
                }
            }
            Ok(()) => {}
            Err(e) => {
                if !self.budget.stopped() {
                    self.fail(what, &e.to_string());
                    if matches!(e, mlua::Error::MemoryError(_))
                        || self.budget.aborted.load(Ordering::Relaxed) == ABORT_MEMORY
                    {
                        let _ = self.lua.gc_collect();
                        if self.lua.used_memory() > MEM_LIMIT / 2 {
                            self.discard = true;
                        }
                    }
                }
            }
        }
    }

    fn fail(&mut self, what: &str, err: &str) {
        let body = format!("{what}: {err}");
        eprintln!("mod-script: {body}");
        if !std::mem::replace(&mut self.notified, true) {
            lock(&self.shared).effects.push(Effect::Notify {
                title: "init.lua".into(),
                body,
                slot: None,
            });
        }
    }

    fn flush(&self) {
        if !self.budget.stopped() && !lock(&self.shared).effects.is_empty() {
            self.waker.wake();
        }
    }
}

fn is_mem_err_val(v: &mlua::Value) -> bool {
    matches!(v, mlua::Value::String(s) if s.as_bytes().as_ref() == b"not enough memory")
}

fn check_protected(res: mlua::Result<MultiValue>, b: &Budget) -> mlua::Result<MultiValue> {
    match res {
        Err(mlua::Error::MemoryError(_)) => Err(b.abort_memory()),
        Err(e) => {
            if b.aborted() {
                b.check()?;
            }
            Err(e)
        }
        Ok(vals) => {
            if vals.front() == Some(&mlua::Value::Boolean(false))
                && vals.get(1).is_some_and(is_mem_err_val)
            {
                return Err(b.abort_memory());
            }
            if b.aborted() {
                b.check()?;
            }
            Ok(vals)
        }
    }
}

fn wrap_protected(lua: &Lua, budget: &Arc<Budget>) -> mlua::Result<()> {
    let globals = lua.globals();

    let raw_pcall: Function = globals.get("pcall")?;
    let b = budget.clone();
    globals.set(
        "pcall",
        lua.create_function(move |_, args: MultiValue| {
            b.check()?;
            check_protected(raw_pcall.call(args), &b)
        })?,
    )?;

    let raw_xpcall: Function = globals.get("xpcall")?;
    let b = budget.clone();
    globals.set(
        "xpcall",
        lua.create_function(move |lua, mut args: MultiValue| {
            b.check()?;
            let f = args.pop_front().unwrap_or(mlua::Value::Nil);
            let msgh = match args.pop_front() {
                Some(mlua::Value::Function(h)) => {
                    let bh = b.clone();
                    mlua::Value::Function(lua.create_function(move |_, err: mlua::Value| {
                        if is_mem_err_val(&err) {
                            let _ = bh.abort_memory();
                            return Ok(err);
                        }
                        if bh.aborted() {
                            return Ok(err);
                        }
                        h.call::<mlua::Value>(err)
                    })?)
                }
                Some(other) => other,
                None => mlua::Value::Nil,
            };
            let mut call_args = MultiValue::new();
            call_args.push_back(f);
            call_args.push_back(msgh);
            call_args.extend(args);
            check_protected(raw_xpcall.call(call_args), &b)
        })?,
    )?;

    if let Ok(coro) = globals.get::<Table>("coroutine")
        && let Ok(raw_resume) = coro.get::<Function>("resume")
    {
        let b = budget.clone();
        coro.set(
            "resume",
            lua.create_function(move |_, args: MultiValue| {
                b.check()?;
                check_protected(raw_resume.call(args), &b)
            })?,
        )?;
    }

    Ok(())
}

fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<mlua::Value> {
    Ok(match v {
        Value::Null => mlua::Value::Nil,
        Value::Bool(b) => mlua::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => mlua::Value::Integer(i),
            None => mlua::Value::Number(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => mlua::Value::String(lua.create_string(s)?),
        Value::Array(items) => {
            let t = lua.create_table()?;
            for (i, x) in items.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, x)?)?;
            }
            mlua::Value::Table(t)
        }
        Value::Object(map) => {
            let t = lua.create_table()?;
            for (k, x) in map {
                t.raw_set(k.as_str(), to_lua(lua, x)?)?;
            }
            mlua::Value::Table(t)
        }
    })
}

#[cfg(test)]
mod tests;
