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
    slot: u64,
    agent: Option<String>,
    account: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    context_pct: Option<Value>,
    cwd: Option<String>,
    branch: Option<String>,
    state: String,
    since: String,
}

#[derive(Clone, Copy, Debug)]
struct PaneLocation {
    focused: bool,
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

    fn start(&mut self, config: &Value, cx: &mut Ctx) {
        self.monitor.take();
        let dir = config
            .get("state_dir")
            .and_then(Value::as_str)
            .map(|dir| PathBuf::from(dir).join("panes"))
            .or_else(panes_dir);
        if let Some(dir) = dir {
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
        if args.is_empty() {
            return Err("usage: agents.reply <text> [<slot>|all]".into());
        }
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target = args.last().and_then(|last| {
            if last == "all" {
                Some(ReplyTarget::All)
            } else {
                last.parse::<u64>().ok().map(ReplyTarget::Slot)
            }
        });
        let text_end = if target.is_some() {
            args.len() - 1
        } else {
            args.len()
        };
        if text_end == 0 {
            return Err("agents.reply needs text".into());
        }
        let text = args[..text_end].join(" ");
        let slots: Vec<u64> = match target {
            Some(ReplyTarget::All) => shared
                .locations
                .iter()
                .filter_map(|(slot, loc)| loc.shell.then_some(*slot))
                .collect(),
            Some(ReplyTarget::Slot(slot)) => {
                if !shared.locations.get(&slot).is_some_and(|loc| loc.shell) {
                    return Err(format!("no shell pane {slot}"));
                }
                vec![slot]
            }
            None => {
                let focused = shared
                    .locations
                    .iter()
                    .find_map(|(slot, loc)| (loc.focused && loc.shell).then_some(*slot))
                    .ok_or_else(|| "no focused shell pane".to_owned())?;
                vec![focused]
            }
        };
        if slots.is_empty() {
            return Err("no shell panes".into());
        }
        let mut slots = slots;
        slots.sort_unstable();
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
    let mut seen = BTreeSet::new();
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
        seen.insert(slot);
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
    for (slot, pane) in previous {
        if allowed.contains(slot) && !seen.contains(slot) && !panes.contains_key(slot) {
            let file = dir.join(format!("{slot}.json"));
            if file.exists() {
                panes.insert(*slot, pane.clone());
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
    let since = value.get("since")?.as_str()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(Pane {
        slot,
        agent: text("agent"),
        account: text("account"),
        model: text("model"),
        effort: text("effort"),
        context_pct: value
            .get("context_pct")
            .filter(|value| value.is_number())
            .cloned(),
        cwd: text("cwd"),
        branch: text("branch"),
        state: state.into(),
        since: since.into(),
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
            let focused = pane
                .get("focused")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            locations.insert(
                slot,
                PaneLocation {
                    focused,
                    shell: kind == "shell",
                },
            );
        }
    }
    locations
}

fn ordered_waiting(panes: &BTreeMap<u64, Pane>) -> Vec<u64> {
    let mut waiting: Vec<_> = panes
        .values()
        .filter(|pane| pane.state == "waiting")
        .collect();
    waiting.sort_by(|a, b| a.since.cmp(&b.since).then(a.slot.cmp(&b.slot)));
    waiting.into_iter().map(|pane| pane.slot).collect()
}

fn state_payload(panes: &BTreeMap<u64, Pane>) -> Value {
    let values: Map<String, Value> = panes
        .iter()
        .map(|(slot, pane)| {
            let mut value = Map::new();
            value.insert("pane".into(), json!(pane.slot));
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

    fn write_pane(dir: &Path, slot: u64, state: &str, since: &str) {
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
        write_pane(&dir, 1, "waiting", "2026-11-23T10:00:00Z");
        fs::write(dir.join("2.json"), "{").unwrap();
        write_pane(&dir, 9, "waiting", "2026-11-23T09:00:00Z");
        let panes = read_panes(&dir, &BTreeSet::from([1, 2]), &BTreeMap::new());
        let payload = state_payload(&panes);
        assert_eq!(payload["waiting"], json!([1]));
        assert_eq!(payload["panes"]["1"]["agent"], "claude");
        assert_eq!(payload["panes"]["1"]["context_pct"], 42.5);
        assert!(payload["panes"].get("2").is_none());
        assert!(payload["panes"].get("9").is_none());
        let retained = read_panes(&dir, &BTreeSet::from([1, 2]), &panes);
        assert_eq!(retained[&1], panes[&1]);
        assert!(!retained.contains_key(&2));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn identical_scan_does_not_wake_or_replace_state() {
        let dir = tmp();
        write_pane(&dir, 1, "working", "2026-11-23T10:00:00Z");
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
        write_pane(&dir, 1, "waiting", "2026-11-23T10:00:00Z");
        let (wake_tx, wake_rx) = mpsc::channel();
        let waker = Waker::new(move || {
            let _ = wake_tx.send(());
        });
        let mut module = AgentsModule::default();
        let config = json!({ "state_dir": root });
        module.start(&config, &mut Ctx::new(None, false, waker.clone()));
        module.start(&config, &mut Ctx::new(None, false, waker.clone()));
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

        write_pane(&dir, 1, "working", "2026-11-23T10:01:00Z");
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
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn waiting_queue_sorts_by_since_and_emits_tab_and_focus_commands() {
        let module = AgentsModule::default();
        {
            let mut shared = module.shared.lock().unwrap();
            shared.locations = parse_layout(&layout());
            for (slot, since) in [(2, "2026-11-23T10:00:00Z"), (3, "2026-11-23T09:00:00Z")] {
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
    fn reply_targets_focused_specific_and_all_shells() {
        let module = AgentsModule::default();
        module.shared.lock().unwrap().locations = parse_layout(&layout());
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
            run_reply(&module, &["hello", "there"]),
            vec![Effect::Run(Command::new(
                "shell.send",
                vec!["--submit".into(), "1".into(), "hello there".into()]
            ))]
        );
        assert_eq!(
            run_reply(&module, &["yes", "3"]),
            vec![Effect::Run(Command::new(
                "shell.send",
                vec!["--submit".into(), "3".into(), "yes".into()]
            ))]
        );
        assert_eq!(
            run_reply(&module, &["run", "all"]),
            vec![
                Effect::Run(Command::new(
                    "shell.send",
                    vec!["--submit".into(), "1".into(), "run".into()],
                )),
                Effect::Run(Command::new(
                    "shell.send",
                    vec!["--submit".into(), "2".into(), "run".into()],
                )),
                Effect::Run(Command::new(
                    "shell.send",
                    vec!["--submit".into(), "3".into(), "run".into()],
                )),
            ]
        );
    }
}
