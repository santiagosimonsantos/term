use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, Table, VmState};
use serde_json::Value;
use term_core::{
    BusEvent, Command, Component, Ctx, Effect, KeyChord, Module, ModuleRegistry, Waker,
};

const PREFIX: &str = "lua.";
const SYNC: &str = "app.sync";
const BUDGET: Duration = Duration::from_millis(50);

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
    jobs: Sender<Job>,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
struct Shared {
    effects: Vec<Effect>,
    loaded: bool,
    commands: HashMap<String, String>,
    events: HashSet<String>,
}

enum Job {
    Command(String, Vec<String>),
    Event(BusEvent),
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
            if !shared.loaded || shared.events.contains(&ev.name) {
                let _ = worker.jobs.send(Job::Event(ev.clone()));
            }
        }
    }

    fn start(&mut self, _: &Value, cx: &mut Ctx) {
        self.worker = None;
        if !self.init.is_file() {
            return;
        }
        let (jobs, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (init, s, waker) = (self.init.clone(), shared.clone(), cx.waker());
        let spawned = std::thread::Builder::new()
            .name("lua".into())
            .spawn(move || run(&init, &rx, s, waker));
        match spawned {
            Ok(_) => self.worker = Some(Worker { jobs, shared }),
            Err(e) => eprintln!("mod-script: cannot start lua thread: {e}"),
        }
    }
}

fn run(init: &Path, jobs: &Receiver<Job>, shared: Arc<Mutex<Shared>>, waker: Waker) {
    let mut vm = match Vm::new(shared.clone(), waker) {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("mod-script: {e}");
            lock(&shared).loaded = true;
            return;
        }
    };
    vm.load(init);
    for job in jobs {
        match job {
            Job::Command(name, args) => vm.command(&name, args),
            Job::Event(ev) => vm.event(&ev),
        }
    }
}

struct Vm {
    lua: Lua,
    commands: Table,
    events: Table,
    shared: Arc<Mutex<Shared>>,
    waker: Waker,
    notified: bool,
}

fn bad(what: &str, s: &str) -> mlua::Error {
    mlua::Error::runtime(format!("bad {what} {s:?}"))
}

impl Vm {
    fn new(shared: Arc<Mutex<Shared>>, waker: Waker) -> mlua::Result<Vm> {
        let lua = Lua::new();
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(1000),
            |lua, _| match lua.app_data_ref::<Instant>() {
                Some(deadline) if Instant::now() >= *deadline => {
                    Err(mlua::Error::runtime("took longer than 50 ms"))
                }
                _ => Ok(VmState::Continue),
            },
        )?;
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
            waker,
            notified: false,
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
            self.enter(&ev.name, |lua| f.call::<()>(to_lua(lua, &ev.payload)?));
        }
        self.flush();
    }

    fn enter(&mut self, what: &str, f: impl FnOnce(&Lua) -> mlua::Result<()>) {
        self.lua.set_app_data(Instant::now() + BUDGET);
        if let Err(e) = f(&self.lua) {
            self.fail(what, &e.to_string());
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
        if !lock(&self.shared).effects.is_empty() {
            self.waker.wake();
        }
    }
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
