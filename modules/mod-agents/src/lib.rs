use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use notify::{Event, EventKind, RecursiveMode, Watcher};
use serde_json::{Map, Value, json};
use term_core::{BusEvent, Command, Ctx, Module, ModuleRegistry};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pane {
    agent: Option<String>,
    account: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    context_pct: Option<Value>,
    cwd: Option<String>,
    branch: Option<String>,
    state: String,
    since: u64,
}

#[derive(Clone, Copy, Debug)]
struct PaneLocation {
    shell: bool,
}

#[derive(Default)]
struct Shared {
    panes: BTreeMap<u64, Pane>,
    locations: HashMap<u64, PaneLocation>,
    pending: Option<Value>,
}

struct Monitor {
    stop: Arc<std::sync::atomic::AtomicBool>,
    wake: mpsc::Sender<notify::Result<Event>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.wake.send(Ok(Event::new(EventKind::Other)));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub struct AgentsModule {
    shared: Arc<Mutex<Shared>>,
    monitor: Option<Monitor>,
}

impl Module for AgentsModule {
    fn name(&self) -> &'static str {
        "agents"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.command("agents.next-waiting", "Focus the next waiting agent");
        reg.command("agents.reply", "Send a reply to an agent pane");
        reg.subscribe("layout.changed");
        reg.subscribe("app.sync");
    }

    fn create(
        &mut self,
        _kind: &str,
        _config: &Value,
        _cx: &mut Ctx,
    ) -> Option<Box<dyn term_core::Component>> {
        None
    }

    fn start(&mut self, _config: &Value, cx: &mut Ctx) {
        self.monitor.take();
        if let Some(dir) = panes_dir() {
            self.monitor = start_monitor(dir, self.shared.clone(), cx.waker());
        } else {
            eprintln!("mod-agents: TERM_SOCKET is unset");
        }
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        match cmd.name.as_str() {
            "agents.next-waiting" => self.next_waiting(cx),
            "agents.reply" => self.reply(&cmd.args, cx),
            _ => Err(format!("unknown agents command: {}", cmd.name)),
        }
    }

    fn on_bus(&mut self, ev: &BusEvent, cx: &mut Ctx) {
        match ev.name.as_str() {
            "layout.changed" => self.layout_changed(&ev.payload, cx),
            "app.sync" => {
                if let Some(payload) = self
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pending
                    .take()
                {
                    cx.publish("agents.state", payload);
                }
            }
            _ => {}
        }
    }
}

impl AgentsModule {
    fn layout_changed(&mut self, payload: &Value, cx: &mut Ctx) {
        let locations = parse_layout(payload);
        let changed = {
            let mut shared = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.locations = locations;
            let allowed: BTreeSet<_> = shared.locations.keys().copied().collect();
            let previous = shared.panes.clone();
            shared.panes.retain(|slot, _| allowed.contains(slot));
            if shared.panes != previous {
                shared.pending = None;
                Some(state_payload(&shared.panes))
            } else {
                None
            }
        };
        if let Some(payload) = changed {
            cx.publish("agents.state", payload);
        }
        if let Some(monitor) = &self.monitor {
            let _ = monitor.wake.send(Ok(Event::new(EventKind::Other)));
        }
    }

    fn next_waiting(&self, cx: &mut Ctx) -> Result<(), String> {
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = ordered_waiting(&shared.panes)
            .into_iter()
            .find(|slot| shared.locations.contains_key(slot))
            .ok_or_else(|| "no waiting agents".to_owned())?;
        cx.run(Command::new("pane.focus", vec![next.to_string()]));
        Ok(())
    }

    fn reply(&self, args: &[String], cx: &mut Ctx) -> Result<(), String> {
        if args.len() < 2 {
            return Err("usage: agents.reply <slot|all> <text>".into());
        }
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target = match args[0].as_str() {
            "all" => ReplyTarget::All,
            slot => ReplyTarget::Slot(
                slot.parse::<u64>()
                    .map_err(|_| "expected pane slot or all")?,
            ),
        };
        let text = args[1..].join(" ");
        let slots: Vec<u64> = match target {
            ReplyTarget::All => shared
                .panes
                .iter()
                .filter_map(|(slot, pane)| {
                    (pane.state == "waiting"
                        && shared.locations.get(slot).is_some_and(|loc| loc.shell))
                    .then_some(*slot)
                })
                .collect(),
            ReplyTarget::Slot(slot) => {
                if !shared.locations.get(&slot).is_some_and(|loc| loc.shell) {
                    return Err(format!("no shell pane {slot}"));
                }
                vec![slot]
            }
        };
        if slots.is_empty() {
            return Err("no shell panes".into());
        }
        for slot in slots {
            cx.run(Command::new(
                "shell.send",
                vec!["--submit".into(), slot.to_string(), text.clone()],
            ));
        }
        Ok(())
    }
}

enum ReplyTarget {
    Slot(u64),
    All,
}

fn panes_dir() -> Option<PathBuf> {
    std::env::var_os("TERM_SOCKET")
        .map(PathBuf::from)
        .and_then(|socket| socket.parent().map(|parent| parent.join("panes")))
}

fn start_monitor(
    dir: PathBuf,
    shared: Arc<Mutex<Shared>>,
    waker: term_core::Waker,
) -> Option<Monitor> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thread_stop = stop.clone();
    let (tx, rx) = mpsc::channel();
    let notify_tx = tx.clone();
    let thread = thread::Builder::new()
        .name("agents-state".into())
        .spawn(move || {
            if fs::create_dir_all(&dir).is_err() {
                eprintln!("mod-agents: cannot create state directory");
                return;
            }
            let mut watcher = match notify::recommended_watcher(move |result| {
                let _ = notify_tx.send(result);
            }) {
                Ok(watcher) => watcher,
                Err(_) => {
                    eprintln!("mod-agents: watcher setup failed");
                    return;
                }
            };
            if watcher.watch(&dir, RecursiveMode::NonRecursive).is_err() {
                eprintln!("mod-agents: state watch failed");
                return;
            }
            update_from_dir(&dir, &shared, &waker);
            while !thread_stop.load(std::sync::atomic::Ordering::SeqCst) {
                match rx.recv() {
                    Ok(_) if thread_stop.load(std::sync::atomic::Ordering::SeqCst) => break,
                    Ok(Ok(_)) => update_from_dir(&dir, &shared, &waker),
                    Ok(Err(_)) => eprintln!("mod-agents: state watch failed"),
                    Err(mpsc::RecvError) => break,
                }
            }
        })
        .ok()?;
    Some(Monitor {
        stop,
        wake: tx,
        thread: Some(thread),
    })
}

fn update_from_dir(dir: &Path, shared: &Arc<Mutex<Shared>>, waker: &term_core::Waker) {
    let (allowed, previous) = {
        let state = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            state.locations.keys().copied().collect(),
            state.panes.clone(),
        )
    };
    let mut panes = read_panes(dir, &allowed, &previous);
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    panes.retain(|slot, _| state.locations.contains_key(slot));
    if state.panes != panes {
        state.panes = panes;
        state.pending = Some(state_payload(&state.panes));
        drop(state);
        waker.wake();
    }
}

fn read_panes(
    dir: &Path,
    allowed: &BTreeSet<u64>,
    previous: &BTreeMap<u64, Pane>,
) -> BTreeMap<u64, Pane> {
    let mut panes = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return previous
            .iter()
            .filter(|(slot, _)| allowed.contains(slot))
            .map(|(slot, pane)| (*slot, pane.clone()))
            .collect();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(slot) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        if !allowed.contains(&slot) {
            continue;
        }
        match fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| parse_pane(slot, &value))
        {
            Some(pane) => {
                panes.insert(slot, pane);
            }
            None => {
                eprintln!("mod-agents: ignoring invalid pane state {slot}.json");
                if let Some(pane) = previous.get(&slot) {
                    panes.insert(slot, pane.clone());
                }
            }
        }
    }
    panes
}

fn parse_pane(slot: u64, value: &Value) -> Option<Pane> {
    if value.get("pane").and_then(Value::as_u64) != Some(slot) {
        return None;
    }
    let state = value.get("state")?.as_str()?;
    if !["working", "waiting", "error", "done"].contains(&state) {
        return None;
    }
    let since = value.get("since")?.as_u64()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let context_pct = value
        .get("context_pct")
        .filter(|value| {
            value
                .as_f64()
                .is_some_and(|n| n.is_finite() && (0.0..=100.0).contains(&n))
        })
        .cloned();
    Some(Pane {
        agent: text("agent"),
        account: text("account"),
        model: text("model"),
        effort: text("effort"),
        context_pct,
        cwd: text("cwd"),
        branch: text("branch"),
        state: state.into(),
        since,
    })
}

fn parse_layout(payload: &Value) -> HashMap<u64, PaneLocation> {
    let Some(tabs) = payload.get("tabs").and_then(Value::as_array) else {
        return HashMap::new();
    };
    let mut locations = HashMap::new();
    for tab in tabs {
        let Some(panes) = tab.get("panes").and_then(Value::as_array) else {
            continue;
        };
        for pane in panes {
            let (Some(slot), Some(kind)) = (
                pane.get("slot").and_then(Value::as_u64),
                pane.get("kind").and_then(Value::as_str),
            ) else {
                continue;
            };
            locations.insert(
                slot,
                PaneLocation {
                    shell: kind == "shell",
                },
            );
        }
    }
    locations
}

fn ordered_waiting(panes: &BTreeMap<u64, Pane>) -> Vec<u64> {
    let mut waiting: Vec<_> = panes
        .iter()
        .filter(|(_, pane)| pane.state == "waiting")
        .map(|(slot, pane)| (*slot, pane))
        .collect();
    waiting.sort_by(|(slot_a, pane_a), (slot_b, pane_b)| {
        pane_a.since.cmp(&pane_b.since).then(slot_a.cmp(slot_b))
    });
    waiting.into_iter().map(|(slot, _)| slot).collect()
}

fn state_payload(panes: &BTreeMap<u64, Pane>) -> Value {
    let values: Map<String, Value> = panes
        .iter()
        .map(|(slot, pane)| {
            let mut value = Map::new();
            add_optional(&mut value, "agent", &pane.agent);
            add_optional(&mut value, "account", &pane.account);
            add_optional(&mut value, "model", &pane.model);
            add_optional(&mut value, "effort", &pane.effort);
            if let Some(context_pct) = &pane.context_pct {
                value.insert("context_pct".into(), json!(context_pct));
            }
            add_optional(&mut value, "cwd", &pane.cwd);
            add_optional(&mut value, "branch", &pane.branch);
            value.insert("state".into(), json!(pane.state));
            value.insert("since".into(), json!(pane.since));
            (slot.to_string(), Value::Object(value))
        })
        .collect();
    json!({
        "panes": values,
        "waiting": ordered_waiting(panes),
    })
}

fn add_optional(map: &mut Map<String, Value>, key: &str, value: &Option<String>) {
    if let Some(value) = value {
        map.insert(key.into(), json!(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use term_core::{Effect, SlotId, Waker};

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    fn tmp() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "term-agents-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_pane(dir: &Path, slot: u64, state: &str, since: u64) {
        fs::write(
            dir.join(format!("{slot}.json")),
            json!({
                "pane": slot,
                "agent": "claude",
                "account": "/tmp/account",
                "model": "opus",
                "effort": "high",
                "context_pct": 42.5,
                "cwd": "/work/project",
                "branch": "main",
                "state": state,
                "since": since,
            })
            .to_string(),
        )
        .unwrap();
    }

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn layout() -> Value {
        json!({
            "tabs": [
                {"active": true, "panes": [
                    {"slot": 1, "kind": "shell", "focused": true},
                    {"slot": 2, "kind": "shell", "focused": false}
                ]},
                {"active": false, "panes": [
                    {"slot": 3, "kind": "shell", "focused": false}
                ]}
            ]
        })
    }

    #[test]
    fn reads_contract_state_filters_dead_slots_and_ignores_invalid_json() {
        let dir = tmp();
        write_pane(&dir, 1, "waiting", 1_700_000_000);
        fs::write(dir.join("2.json"), "{").unwrap();
        write_pane(&dir, 9, "waiting", 1_699_999_000);
        let panes = read_panes(&dir, &BTreeSet::from([1, 2]), &BTreeMap::new());
        let payload = state_payload(&panes);
        assert_eq!(payload["waiting"], json!([1]));
        assert_eq!(payload["panes"]["1"]["agent"], "claude");
        assert_eq!(payload["panes"]["1"]["context_pct"], 42.5);
        assert_eq!(payload["panes"]["1"]["since"], 1_700_000_000_u64);
        assert!(payload["panes"]["1"].get("pane").is_none());
        assert!(payload["panes"].get("2").is_none());
        assert!(payload["panes"].get("9").is_none());
        let retained = read_panes(&dir, &BTreeSet::from([1, 2]), &panes);
        assert_eq!(retained[&1], panes[&1]);
        assert!(!retained.contains_key(&2));
        assert!(
            parse_pane(
                1,
                &json!({"pane": 1, "state": "waiting", "since": 1, "context_pct": 101})
            )
            .unwrap()
            .context_pct
            .is_none()
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn identical_scan_does_not_wake_or_replace_state() {
        let dir = tmp();
        write_pane(&dir, 1, "working", 1_700_000_000);
        let shared = Arc::new(Mutex::new(Shared {
            locations: parse_layout(&layout()),
            ..Shared::default()
        }));
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let waker = Waker::new(move || {
            wake_count.fetch_add(1, Ordering::SeqCst);
        });
        update_from_dir(&dir, &shared, &waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        update_from_dir(&dir, &shared, &waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn monitor_publishes_changed_state_after_module_sync_and_restarts_cleanly() {
        let root = tmp();
        let dir = root.join("panes");
        fs::create_dir_all(&dir).unwrap();
        write_pane(&dir, 1, "waiting", 1_700_000_000);
        let (wake_tx, wake_rx) = mpsc::channel();
        let waker = Waker::new(move || {
            let _ = wake_tx.send(());
        });
        let mut module = AgentsModule::default();
        let _env = ENV_LOCK.lock().unwrap();
        let old_socket = std::env::var_os("TERM_SOCKET");
        let socket = root.join("term-test.sock");
        unsafe { std::env::set_var("TERM_SOCKET", &socket) };
        module.start(&Value::Null, &mut Ctx::new(None, false, waker.clone()));
        module.start(&Value::Null, &mut Ctx::new(None, false, waker.clone()));
        module.on_bus(
            &BusEvent {
                name: "layout.changed".into(),
                payload: layout(),
            },
            &mut Ctx::new(None, false, waker),
        );
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let mut sync = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync,
        );
        let effects = sync.take_effects();
        let [Effect::Publish(event)] = effects.as_slice() else {
            panic!("expected one state event");
        };
        assert_eq!(event.name, "agents.state");
        assert_eq!(event.payload["waiting"], json!([1]));

        write_pane(&dir, 1, "working", 1_700_000_060);
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut sync = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync,
        );
        let effects = sync.take_effects();
        let [Effect::Publish(event)] = effects.as_slice() else {
            panic!("expected changed state event");
        };
        assert_eq!(event.payload["waiting"], json!([]));
        assert_eq!(event.payload["panes"]["1"]["state"], "working");

        let mut idle = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut idle,
        );
        assert!(idle.take_effects().is_empty());
        drop(module);
        match old_socket {
            Some(path) => unsafe { std::env::set_var("TERM_SOCKET", path) },
            None => unsafe { std::env::remove_var("TERM_SOCKET") },
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn next_waiting_focuses_oldest_panel_by_unix_seconds() {
        let module = AgentsModule::default();
        {
            let mut shared = module.shared.lock().unwrap();
            shared.locations = parse_layout(&layout());
            for (slot, since) in [(2, 100), (3, 20)] {
                shared.panes.insert(
                    slot,
                    parse_pane(
                        slot,
                        &json!({"pane": slot, "state": "waiting", "since": since}),
                    )
                    .unwrap(),
                );
            }
            assert_eq!(ordered_waiting(&shared.panes), [3, 2]);
        }
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module.next_waiting(&mut cx).unwrap();
        assert_eq!(
            cx.take_effects(),
            vec![Effect::Run(Command::new("pane.focus", vec!["3".into()],))]
        );
    }

    #[test]
    fn reply_targets_specific_and_only_waiting_shells_for_all() {
        let module = AgentsModule::default();
        {
            let mut shared = module.shared.lock().unwrap();
            shared.locations = parse_layout(&layout());
            for (slot, state) in [(1, "waiting"), (2, "working"), (3, "waiting")] {
                shared.panes.insert(
                    slot,
                    parse_pane(slot, &json!({"pane": slot, "state": state, "since": slot}))
                        .unwrap(),
                );
            }
        }
        let run_reply = |module: &AgentsModule, args: &[&str]| {
            let mut cx = Ctx::new(Some(SlotId(1)), true, Waker::new(|| {}));
            module
                .reply(
                    &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
                    &mut cx,
                )
                .unwrap();
            cx.take_effects()
        };
        assert_eq!(
            run_reply(&module, &["1", "hello", "there"]),
            vec![Effect::Run(Command::new(
                "shell.send",
                vec!["--submit".into(), "1".into(), "hello there".into()]
            ))]
        );
        assert_eq!(
            run_reply(&module, &["3", "yes", "2"]),
            vec![Effect::Run(Command::new(
                "shell.send",
                vec!["--submit".into(), "3".into(), "yes 2".into()]
            ))]
        );
        assert_eq!(
            run_reply(&module, &["all", "run", "123"]),
            vec![
                Effect::Run(Command::new(
                    "shell.send",
                    vec!["--submit".into(), "1".into(), "run 123".into()],
                )),
                Effect::Run(Command::new(
                    "shell.send",
                    vec!["--submit".into(), "3".into(), "run 123".into()],
                )),
            ]
        );
    }
}
