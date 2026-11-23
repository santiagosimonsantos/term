use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map, Value};
use term_core::{BusEvent, Command, Ctx, Module, ModuleRegistry, Waker};

const AGENTS: [&str; 3] = ["claude", "codex", "agy"];
const BROADCAST: &str = "all";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InboxConfig {
    bus: Option<PathBuf>,
    orq: Option<PathBuf>,
}

impl InboxConfig {
    fn from_value(config: &Value) -> Self {
        Self {
            bus: path_field(config, "bus"),
            orq: path_field(config, "orq"),
        }
    }

    fn is_empty(&self) -> bool {
        self.bus.is_none() && self.orq.is_none()
    }
}

type Counts = BTreeMap<String, usize>;

struct Shared {
    latest: Counts,
}

struct Monitor {
    stop: Arc<AtomicBool>,
    wake: mpsc::Sender<notify::Result<Event>>,
    thread: Option<JoinHandle<()>>,
    #[cfg(test)]
    exited: Arc<AtomicBool>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.wake.send(Ok(Event::new(EventKind::Other)));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
struct ExitGuard(Arc<AtomicBool>);

#[cfg(test)]
impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct InboxModule {
    config: Option<InboxConfig>,
    published: Option<Counts>,
    shared: Option<Arc<Mutex<Shared>>>,
    monitor: Option<Monitor>,
}

impl InboxModule {
    fn publish_if_changed(&mut self, next: Counts, cx: &mut Ctx) {
        if self.published.as_ref() == Some(&next) {
            return;
        }
        if self.published.is_none() && next.is_empty() {
            return;
        }
        cx.publish("inbox.changed", counts_payload(&next));
        self.published = Some(next);
    }
}

impl Module for InboxModule {
    fn name(&self) -> &'static str {
        "inbox"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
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
        let next_cfg = InboxConfig::from_value(config);
        if self.config.as_ref() == Some(&next_cfg)
            && (next_cfg.is_empty() || self.monitor.is_some())
        {
            return;
        }

        self.monitor.take();
        self.shared = None;
        if next_cfg.is_empty() {
            self.publish_if_changed(BTreeMap::new(), cx);
        } else {
            let mut cache = BusCache::default();
            let initial = read_counts(&next_cfg, &mut cache);
            self.publish_if_changed(initial.clone(), cx);
            let shared = Arc::new(Mutex::new(Shared { latest: initial }));
            self.monitor = start_monitor(next_cfg.clone(), cache, shared.clone(), cx.waker());
            self.shared = Some(shared);
        }
        self.config = Some(next_cfg);
    }

    fn command(&mut self, cmd: &Command, _cx: &mut Ctx) -> Result<(), String> {
        Err(format!("unknown inbox command: {}", cmd.name))
    }

    fn on_bus(&mut self, ev: &BusEvent, cx: &mut Ctx) {
        if ev.name == "app.sync"
            && let Some(shared) = &self.shared
        {
            let latest = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .latest
                .clone();
            self.publish_if_changed(latest, cx);
        }
    }
}

struct WatchTargets {
    bus: Option<PathBuf>,
    orq: Option<PathBuf>,
    bus_recursive: bool,
    orq_recursive: bool,
}

impl WatchTargets {
    fn from_config(config: &InboxConfig) -> Self {
        Self {
            bus: config.bus.clone(),
            orq: config.orq.clone(),
            bus_recursive: false,
            orq_recursive: false,
        }
    }

    fn sync_watches(&mut self, watcher: &mut RecommendedWatcher, watched: &mut BTreeSet<PathBuf>) {
        if let Some(bus) = &self.bus {
            self.bus_recursive = ensure_watch(watcher, bus, self.bus_recursive, watched);
        }
        if let Some(orq) = &self.orq {
            self.orq_recursive = ensure_watch(watcher, orq, self.orq_recursive, watched);
        }
    }
}

fn ensure_watch(
    watcher: &mut RecommendedWatcher,
    target: &Path,
    already_recursive: bool,
    watched: &mut BTreeSet<PathBuf>,
) -> bool {
    if already_recursive {
        return true;
    }
    if target.is_dir() {
        if watcher.watch(target, RecursiveMode::Recursive).is_ok() {
            watched.insert(target.to_path_buf());
            return true;
        }
    } else if let Some(parent) = target.parent()
        && parent.is_dir()
        && !watched.contains(parent)
        && watcher.watch(parent, RecursiveMode::NonRecursive).is_ok()
    {
        watched.insert(parent.to_path_buf());
    }
    false
}

fn start_monitor(
    config: InboxConfig,
    mut cache: BusCache,
    shared: Arc<Mutex<Shared>>,
    waker: Waker,
) -> Option<Monitor> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    #[cfg(test)]
    let exited = Arc::new(AtomicBool::new(false));
    #[cfg(test)]
    let thread_exited = exited.clone();
    let (tx, rx) = mpsc::channel();
    let notify_tx = tx.clone();
    let thread = thread::Builder::new()
        .name("inbox-watcher".into())
        .spawn(move || {
            #[cfg(test)]
            let _exit_guard = ExitGuard(thread_exited);
            let mut watcher = match notify::recommended_watcher(move |result| {
                let _ = notify_tx.send(result);
            }) {
                Ok(watcher) => watcher,
                Err(_) => {
                    eprintln!("mod-inbox: watcher setup failed");
                    return;
                }
            };
            let mut targets = WatchTargets::from_config(&config);
            let mut watched = BTreeSet::new();
            targets.sync_watches(&mut watcher, &mut watched);
            refresh_counts(&config, &mut cache, &shared, &waker);

            while !thread_stop.load(Ordering::SeqCst) {
                match rx.recv() {
                    Ok(_) if thread_stop.load(Ordering::SeqCst) => break,
                    Ok(Ok(ev)) => {
                        if !is_relevant(&ev, &config) {
                            continue;
                        }
                        targets.sync_watches(&mut watcher, &mut watched);
                        refresh_counts(&config, &mut cache, &shared, &waker);
                    }
                    Ok(Err(_)) => eprintln!("mod-inbox: watch failed"),
                    Err(mpsc::RecvError) => break,
                }
            }
        })
        .ok()?;
    Some(Monitor {
        stop,
        wake: tx,
        thread: Some(thread),
        #[cfg(test)]
        exited,
    })
}

fn is_relevant(ev: &Event, config: &InboxConfig) -> bool {
    if matches!(ev.kind, EventKind::Access(_)) {
        return false;
    }
    if ev.paths.is_empty() {
        return true;
    }
    ev.paths.iter().any(|path| path_affects(path, config))
}

fn path_affects(path: &Path, config: &InboxConfig) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.ends_with(".tmp") {
        return false;
    }
    if let Some(bus) = &config.bus {
        if path == bus
            || path == bus.join("messages.jsonl")
            || path.starts_with(bus.join("cursors"))
        {
            return true;
        }
        if bus.parent().is_some_and(|p| path == p) {
            return true;
        }
    }
    if let Some(orq) = &config.orq {
        if path == orq || orq.parent().is_some_and(|p| path == p) {
            return true;
        }
        if let Ok(rel) = path.strip_prefix(orq) {
            let mut parts = rel.components();
            let first = parts.next().and_then(|c| c.as_os_str().to_str());
            let second = parts.next().and_then(|c| c.as_os_str().to_str());
            let third = parts.next();
            if first.is_some_and(|s| !s.starts_with('.'))
                && third.is_none()
                && second.is_none_or(|f| !f.starts_with('.') && f != "leidos")
            {
                return true;
            }
        }
    }
    false
}

fn refresh_counts(
    config: &InboxConfig,
    cache: &mut BusCache,
    shared: &Arc<Mutex<Shared>>,
    waker: &Waker,
) {
    let next = read_counts(config, cache);
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.latest != next {
        state.latest = next;
        drop(state);
        waker.wake();
    }
}

fn path_field(config: &Value, key: &str) -> Option<PathBuf> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_home)
        .map(|path| canonical_or_self(&path))
}

fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .ok()
        .or_else(|| {
            let parent = fs::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

fn expand_home(raw: &str) -> PathBuf {
    if (raw == "~" || raw.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let mut path = PathBuf::from(home);
        if let Some(rest) = raw.strip_prefix("~/") {
            path.push(rest);
        }
        return path;
    }
    PathBuf::from(raw)
}

fn counts_payload(counts: &Counts) -> Value {
    let map: Map<String, Value> = counts
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(name, count)| (name.clone(), Value::from(*count)))
        .collect();
    Value::Object(map)
}

#[derive(Default)]
struct BusCache {
    offset: u64,
    msgs: Vec<(u64, String, String)>,
    recipients: BTreeSet<String>,
}

impl BusCache {
    fn reset(&mut self) {
        self.offset = 0;
        self.msgs.clear();
        self.recipients.clear();
    }

    fn sync(&mut self, bus: &Path) {
        let Ok(mut file) = File::open(bus.join("messages.jsonl")) else {
            self.reset();
            return;
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.reset();
        }
        if len == self.offset {
            return;
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_err() || buf.is_empty() {
            return;
        }

        let consumed = complete_len(&buf);
        if consumed == 0 {
            return;
        }
        let root = bus.parent();
        let text = String::from_utf8_lossy(&buf[..consumed]);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let (Some(id), Some(from), Some(to)) = (
                val.get("id").and_then(Value::as_u64),
                val.get("from").and_then(Value::as_str),
                val.get("to").and_then(Value::as_str),
            ) else {
                continue;
            };
            if let Some(cwd) = val.get("cwd").and_then(Value::as_str)
                && root.is_none_or(|r| Path::new(cwd) != r)
            {
                continue;
            }
            if to != BROADCAST {
                self.recipients.insert(to.to_owned());
            }
            self.msgs.push((id, from.to_owned(), to.to_owned()));
        }
        self.offset += consumed as u64;
    }
}

fn complete_len(buf: &[u8]) -> usize {
    if buf.ends_with(b"\n") {
        return buf.len();
    }
    let last_nl = buf.iter().rposition(|&b| b == b'\n');
    let tail = match last_nl {
        Some(i) => &buf[i + 1..],
        None => buf,
    };
    if serde_json::from_slice::<Value>(tail).is_ok() {
        buf.len()
    } else {
        last_nl.map_or(0, |i| i + 1)
    }
}

fn read_counts(config: &InboxConfig, cache: &mut BusCache) -> Counts {
    let mut counts = BTreeMap::new();
    if let Some(bus) = &config.bus {
        count_bus(bus, cache, &mut counts);
    }
    if let Some(orq) = &config.orq {
        count_orq(orq, &mut counts);
    }
    counts.retain(|_, count| *count > 0);
    counts
}

fn count_bus(bus: &Path, cache: &mut BusCache, counts: &mut Counts) {
    cache.sync(bus);
    if cache.msgs.is_empty() {
        return;
    }
    let cursors = read_cursors(&bus.join("cursors"));
    let mut recipients: BTreeSet<String> = AGENTS.iter().map(|s| (*s).to_owned()).collect();
    recipients.extend(cursors.keys().cloned());
    recipients.extend(cache.recipients.iter().cloned());

    for (id, from, to) in &cache.msgs {
        if to == BROADCAST {
            for agent in &recipients {
                if agent != from && *id > cursor_for(&cursors, agent) {
                    *counts.entry(agent.clone()).or_insert(0) += 1;
                }
            }
        } else if to != from && *id > cursor_for(&cursors, to) {
            *counts.entry(to.clone()).or_insert(0) += 1;
        }
    }
}

fn read_cursors(dir: &Path) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".tmp") || name.contains('@') {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&path) {
            let id = text.trim().parse::<u64>().unwrap_or(0);
            out.insert(name.to_owned(), id);
        }
    }
    out
}

fn cursor_for(cursors: &HashMap<String, u64>, agent: &str) -> u64 {
    cursors.get(agent).copied().unwrap_or(0)
}

fn count_orq(dir: &Path, counts: &mut Counts) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(files) = fs::read_dir(&path) else {
            continue;
        };
        let unread = files
            .flatten()
            .filter(|item| {
                let p = item.path();
                item.file_type().is_ok_and(|t| t.is_file())
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.starts_with('.'))
                    && p.extension().and_then(|e| e.to_str()) == Some("md")
            })
            .count();
        if unread > 0 {
            *counts.entry(name.to_owned()).or_insert(0) += unread;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    use serde_json::json;
    use term_core::Effect;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir =
                std::env::temp_dir().join(format!("term-inbox-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) {
            let p = self.0.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(p, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn counts_bus_and_orq_unreads_including_broadcast_and_missing_files() {
        let dir = TempDir::new("counts");
        let bus = dir.0.join("bus");
        let orq = dir.0.join("orq");
        let mut cache = BusCache::default();

        assert!(
            read_counts(
                &InboxConfig {
                    bus: Some(bus.clone()),
                    orq: Some(orq.clone()),
                },
                &mut cache,
            )
            .is_empty()
        );

        dir.write("bus/cursors/claude", "2");
        dir.write("bus/cursors/codex", "1");
        dir.write("bus/cursors/codex@_wt_c", "5");
        let root = dir.0.to_str().unwrap();
        dir.write(
            "bus/messages.jsonl",
            &format!(
                concat!(
                    "{{\"id\":1,\"from\":\"claude\",\"to\":\"codex\"}}\n",
                    "{{\"id\":2,\"from\":\"codex\",\"to\":\"claude\"}}\n",
                    "{{\"id\":3,\"from\":\"agy\",\"to\":\"claude\"}}\n",
                    "{{\"id\":4,\"from\":\"claude\",\"to\":\"all\"}}\n",
                    "{{broken json\n",
                    "{{\"id\":5,\"from\":\"agy\",\"to\":\"codex\",\"cwd\":\"/wt/c\"}}\n",
                    "{{\"id\":6,\"from\":\"agy\",\"to\":\"claude\",\"cwd\":\"{root}\"}}\n",
                ),
                root = root
            ),
        );

        dir.write("orq/claude/20261123-01.md", "hi\n");
        dir.write("orq/claude/leidos/20261123-00.md", "read\n");
        dir.write("orq/claude/.tmp.md", "hidden\n");
        dir.write("orq/claude/draft.md.tmp", "tmp\n");

        let counts = read_counts(
            &InboxConfig {
                bus: Some(bus),
                orq: Some(orq),
            },
            &mut cache,
        );
        assert_eq!(counts.get("claude"), Some(&3));
        assert_eq!(counts.get("codex"), Some(&1));
        assert_eq!(counts.get("agy"), Some(&1));
        assert!(!counts.contains_key("all"));
    }

    #[test]
    fn reads_messages_incrementally_and_resets_when_file_shrinks() {
        let dir = TempDir::new("incremental");
        let bus = dir.0.join("bus");
        let cfg = InboxConfig {
            bus: Some(bus.clone()),
            orq: None,
        };
        let mut cache = BusCache::default();

        let line1 = "{\"id\":1,\"from\":\"codex\",\"to\":\"claude\"}\n";
        dir.write("bus/messages.jsonl", line1);
        let counts = read_counts(&cfg, &mut cache);
        assert_eq!(counts.get("claude"), Some(&1));
        assert_eq!(cache.offset, line1.len() as u64);

        let line1_edited = "{\"id\":1,\"from\":\"codex\",\"to\":\"agy   \"}\n";
        let line2 = "{\"id\":2,\"from\":\"agy\",\"to\":\"codex\"}\n";
        assert_eq!(line1.len(), line1_edited.len());
        dir.write("bus/messages.jsonl", &format!("{line1_edited}{line2}"));
        let counts = read_counts(&cfg, &mut cache);
        assert_eq!(counts.get("claude"), Some(&1));
        assert_eq!(counts.get("codex"), Some(&1));
        assert_eq!(counts.get("agy"), None);
        assert_eq!(cache.offset, (line1_edited.len() + line2.len()) as u64);

        let shrunk = "{\"id\":1,\"from\":\"codex\",\"to\":\"agy\"}\n";
        dir.write("bus/messages.jsonl", shrunk);
        let counts = read_counts(&cfg, &mut cache);
        assert_eq!(counts.get("agy"), Some(&1));
        assert_eq!(counts.get("claude"), None);
        assert_eq!(counts.get("codex"), None);
        assert_eq!(cache.offset, shrunk.len() as u64);
    }

    #[test]
    fn holds_offset_on_incomplete_trailing_line_until_completed() {
        let dir = TempDir::new("partial");
        let bus = dir.0.join("bus");
        let cfg = InboxConfig {
            bus: Some(bus),
            orq: None,
        };
        let mut cache = BusCache::default();

        let line1 = "{\"id\":1,\"from\":\"a\",\"to\":\"claude\"}\n";
        let partial = "{\"id\":2,\"from\":\"a\",\"to\":\"claude";
        dir.write("bus/messages.jsonl", &format!("{line1}{partial}"));
        let counts = read_counts(&cfg, &mut cache);
        assert_eq!(counts.get("claude"), Some(&1));
        assert_eq!(cache.offset, line1.len() as u64);

        let full = format!("{line1}{partial}\"}}\n");
        dir.write("bus/messages.jsonl", &full);
        let counts = read_counts(&cfg, &mut cache);
        assert_eq!(counts.get("claude"), Some(&2));
        assert_eq!(cache.offset, full.len() as u64);
    }

    fn wait_until_published(
        module: &mut InboxModule,
        waker: &Waker,
        wake_rx: &mpsc::Receiver<()>,
        expected: Value,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut latest = None;
        while Instant::now() < deadline {
            let mut cx = Ctx::new(None, false, waker.clone());
            module.on_bus(
                &BusEvent {
                    name: "app.sync".into(),
                    payload: Value::Null,
                },
                &mut cx,
            );
            for effect in cx.take_effects() {
                if let Effect::Publish(ev) = effect
                    && ev.name == "inbox.changed"
                {
                    latest = Some(ev.payload);
                }
            }
            if latest.as_ref() == Some(&expected) {
                return;
            }
            let _ = wake_rx.recv_timeout(Duration::from_millis(25));
        }
        panic!("timed out waiting for {expected}, last seen: {latest:?}");
    }

    #[test]
    fn start_and_sync_emit_only_on_change_and_hide_when_zero() {
        let dir = TempDir::new("sync");
        let bus = dir.0.join("bus");
        let orq = dir.0.join("orq");
        dir.write("bus/cursors/claude", "1");
        dir.write(
            "bus/messages.jsonl",
            "{\"id\":1,\"from\":\"codex\",\"to\":\"claude\"}\n",
        );

        let (wake_tx, wake_rx) = mpsc::channel();
        let waker = Waker::new(move || {
            let _ = wake_tx.send(());
        });

        let mut module = InboxModule::default();
        let cfg = json!({
            "bus": bus.to_str().unwrap(),
            "orq": orq.to_str().unwrap(),
        });

        let mut start_cx = Ctx::new(None, false, waker.clone());
        module.start(&cfg, &mut start_cx);
        assert!(start_cx.take_effects().is_empty());

        let mut sync_cx = Ctx::new(None, false, waker.clone());
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync_cx,
        );
        assert!(sync_cx.take_effects().is_empty());

        dir.write(
            "bus/messages.jsonl",
            "{\"id\":1,\"from\":\"codex\",\"to\":\"claude\"}\n{\"id\":2,\"from\":\"agy\",\"to\":\"all\"}\n",
        );
        wait_until_published(
            &mut module,
            &waker,
            &wake_rx,
            json!({"claude": 1, "codex": 1}),
        );

        let mut idle_cx = Ctx::new(None, false, waker.clone());
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut idle_cx,
        );
        assert!(idle_cx.take_effects().is_empty());

        dir.write("bus/cursors/claude", "2");
        dir.write("bus/cursors/codex", "2");
        wait_until_published(&mut module, &waker, &wake_rx, json!({}));
    }

    #[test]
    fn reload_keeps_thread_on_same_config_and_stops_monitor_on_change() {
        let dir = TempDir::new("reload");
        let bus_a = dir.0.join("bus-a");
        let bus_b = dir.0.join("bus-b");
        dir.write("bus-a/messages.jsonl", "");
        dir.write("bus-b/messages.jsonl", "");

        let mut module = InboxModule::default();
        let waker = Waker::new(|| {});
        let cfg_a = json!({ "bus": bus_a.to_str().unwrap() });
        let cfg_b = json!({ "bus": bus_b.to_str().unwrap() });

        let mut cx = Ctx::new(None, false, waker.clone());
        module.start(&cfg_a, &mut cx);
        let monitor_a = module.monitor.as_ref().unwrap();
        let thread_a = monitor_a.thread.as_ref().unwrap().thread().id();
        let exited_a = monitor_a.exited.clone();
        assert!(!exited_a.load(Ordering::SeqCst));

        module.start(&cfg_a, &mut cx);
        let monitor_same = module.monitor.as_ref().unwrap();
        assert_eq!(
            monitor_same.thread.as_ref().unwrap().thread().id(),
            thread_a
        );
        assert!(!exited_a.load(Ordering::SeqCst));

        module.start(&cfg_b, &mut cx);
        assert!(exited_a.load(Ordering::SeqCst));
        let monitor_b = module.monitor.as_ref().unwrap();
        assert_ne!(monitor_b.thread.as_ref().unwrap().thread().id(), thread_a);
        let exited_b = monitor_b.exited.clone();
        assert!(!exited_b.load(Ordering::SeqCst));

        module.start(&json!({}), &mut cx);
        assert!(exited_b.load(Ordering::SeqCst));
        assert!(module.monitor.is_none());
    }

    #[test]
    fn missing_dirs_report_zero_without_creating_files() {
        let dir = TempDir::new("missing");
        let missing_bus = dir.0.join("no-bus");
        let missing_orq = dir.0.join("no-orq");
        let mut module = InboxModule::default();
        let cfg = json!({
            "bus": missing_bus.to_str().unwrap(),
            "orq": missing_orq.to_str().unwrap(),
        });
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module.start(&cfg, &mut cx);
        assert!(cx.take_effects().is_empty());
        assert!(!missing_bus.exists());
        assert!(!missing_orq.exists());
    }
}
