pub mod index;
pub mod panel;
pub mod stats;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Map, Value, json};
use term_core::{BusEvent, Command, Component, Ctx, Effect, Module, ModuleRegistry, Waker};

const DEFAULT_WARN: f64 = 80.0;
const DEFAULT_OVER: f64 = 95.0;
const DEFAULT_POLL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Over,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Over => "over",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct AccountUsage {
    h5: f64,
    d7: f64,
    level: Level,
}

type UsageSnapshot = BTreeMap<String, Option<AccountUsage>>;

#[derive(Clone, Debug, PartialEq)]
struct UsageConfig {
    accounts: BTreeMap<String, PathBuf>,
    warn: f64,
    over: f64,
}

impl UsageConfig {
    fn from_value(config: &Value) -> Self {
        let mut accounts = BTreeMap::new();
        if let Some(map) = config.get("accounts").and_then(Value::as_object) {
            for (name, val) in map {
                if name.is_empty() {
                    continue;
                }
                if let Some(raw) = val.as_str().filter(|s| !s.is_empty()) {
                    accounts.insert(name.clone(), expand_home(raw));
                }
            }
        }
        let warn = threshold(config, "warn", DEFAULT_WARN);
        let over = threshold(config, "over", DEFAULT_OVER);
        Self {
            accounts,
            warn,
            over,
        }
    }
}

struct WatcherShared {
    stop: bool,
    latest: Option<UsageSnapshot>,
}

struct UsageWatcher {
    shared: Arc<(Mutex<WatcherShared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl UsageWatcher {
    fn start(config: UsageConfig, waker: Waker, poll_interval: Duration) -> Self {
        let shared = Arc::new((
            Mutex::new(WatcherShared {
                stop: false,
                latest: None,
            }),
            Condvar::new(),
        ));
        let bg = shared.clone();
        let spawn = move || {
            let first = read_all(&config);
            let mut guard =
                bg.0.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.stop {
                return;
            }
            guard.latest = Some(first);
            drop(guard);
            waker.wake();

            loop {
                let guard =
                    bg.0.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                let (guard, _) =
                    bg.1.wait_timeout_while(guard, poll_interval, |state| !state.stop)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                if guard.stop {
                    break;
                }
                drop(guard);

                let next = read_all(&config);
                let mut guard =
                    bg.0.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                if guard.stop {
                    break;
                }
                if guard.latest.as_ref() != Some(&next) {
                    guard.latest = Some(next);
                    drop(guard);
                    waker.wake();
                }
            }
        };
        let thread = thread::Builder::new()
            .name("usage-watcher".into())
            .spawn(spawn)
            .ok();
        Self { shared, thread }
    }

    fn latest(&self) -> Option<UsageSnapshot> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .latest
            .clone()
    }
}

impl Drop for UsageWatcher {
    fn drop(&mut self) {
        {
            let mut guard = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.stop = true;
            self.shared.1.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct UsageModule {
    config: Option<UsageConfig>,
    published: Option<UsageSnapshot>,
    over_accounts: HashSet<String>,
    watcher: Option<UsageWatcher>,
    poll_interval: Duration,
}

impl Default for UsageModule {
    fn default() -> Self {
        Self {
            config: None,
            published: None,
            over_accounts: HashSet::new(),
            watcher: None,
            poll_interval: DEFAULT_POLL,
        }
    }
}

impl UsageModule {
    #[cfg(test)]
    fn with_poll_interval(poll_interval: Duration) -> Self {
        Self {
            poll_interval,
            ..Self::default()
        }
    }

    fn apply_snapshot(&mut self, next: UsageSnapshot, cx: &mut Ctx) {
        if self.published.as_ref() == Some(&next) {
            return;
        }
        if self.published.is_none() && next.is_empty() {
            return;
        }
        for (name, entry) in &next {
            match entry {
                Some(usage) if usage.level == Level::Over => {
                    if self.over_accounts.insert(name.clone()) {
                        cx.effect(Effect::Notify {
                            title: format!("Uso al tope: {name}"),
                            body: format!(
                                "5h {} % · 7d {} %",
                                usage.h5.round() as i64,
                                usage.d7.round() as i64
                            ),
                            slot: None,
                        });
                    }
                }
                _ => {
                    self.over_accounts.remove(name);
                }
            }
        }
        cx.publish("usage.changed", snapshot_payload(&next));
        self.published = Some(next);
    }
}

impl Module for UsageModule {
    fn name(&self) -> &'static str {
        "usage"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("usage-panel");
        reg.command("usage.open", "open the usage dashboard overlay");
        reg.subscribe("app.sync");
        reg.subscribe("font.changed");
        term_widgets::register_tokens(reg);
        reg.token("chart.up", Some("ui.accent"));
        reg.token("chart.down", Some("ui.muted"));
        reg.token("provider.anthropic", Some("ui.accent"));
        reg.token("provider.openai", Some("chart.up"));
        reg.token("provider.google", Some("ui.accent"));
    }

    fn create(&mut self, kind: &str, config: &Value, _cx: &mut Ctx) -> Option<Box<dyn Component>> {
        if kind != "usage-panel" {
            return None;
        }
        Some(Box::new(panel::UsagePanel::empty(
            panel::metrics_from_config(config),
        )))
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        match cmd.name.as_str() {
            "usage.open" => {
                if !cmd.args.is_empty() {
                    return Err("usage.open takes no arguments".into());
                }
                cx.run(Command {
                    name: "layout.overlay".into(),
                    args: vec!["usage-panel".into()],
                });
                Ok(())
            }
            _ => Err(format!("unknown usage command: {}", cmd.name)),
        }
    }

    fn on_bus(&mut self, ev: &BusEvent, cx: &mut Ctx) {
        if ev.name == "app.sync"
            && let Some(watcher) = &self.watcher
            && let Some(latest) = watcher.latest()
        {
            self.apply_snapshot(latest, cx);
        }
    }

    fn start(&mut self, config: &Value, cx: &mut Ctx) {
        let next_cfg = UsageConfig::from_value(config);
        self.over_accounts
            .retain(|name| next_cfg.accounts.contains_key(name));
        if self.config.as_ref() == Some(&next_cfg)
            && (next_cfg.accounts.is_empty() || self.watcher.is_some())
        {
            return;
        }

        self.watcher = None;
        if next_cfg.accounts.is_empty() {
            self.apply_snapshot(BTreeMap::new(), cx);
        } else {
            self.watcher = Some(UsageWatcher::start(
                next_cfg.clone(),
                cx.waker(),
                self.poll_interval,
            ));
        }
        self.config = Some(next_cfg);
    }
}

fn threshold(config: &Value, key: &str, default: f64) -> f64 {
    config
        .get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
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

fn read_all(config: &UsageConfig) -> UsageSnapshot {
    config
        .accounts
        .iter()
        .map(|(name, dir)| {
            (
                name.clone(),
                read_account_usage(dir, config.warn, config.over),
            )
        })
        .collect()
}

fn read_account_usage(dir: &Path, warn: f64, over: f64) -> Option<AccountUsage> {
    let text = fs::read_to_string(dir.join("usage-last.json")).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    let limits = root.get("rate_limits")?;
    let h5 = limits
        .get("five_hour")?
        .get("used_percentage")?
        .as_f64()
        .filter(|v| v.is_finite())?;
    let d7 = limits
        .get("seven_day")?
        .get("used_percentage")?
        .as_f64()
        .filter(|v| v.is_finite())?;
    let peak = h5.max(d7);
    let level = if peak >= over {
        Level::Over
    } else if peak >= warn {
        Level::Warn
    } else {
        Level::Ok
    };
    Some(AccountUsage { h5, d7, level })
}

fn json_number(v: f64) -> Value {
    if v.fract() == 0.0 && v >= 0.0 && v <= u64::MAX as f64 {
        json!(v as u64)
    } else {
        json!(v)
    }
}

fn snapshot_payload(snapshot: &UsageSnapshot) -> Value {
    let mut map = Map::new();
    for (name, entry) in snapshot {
        let val = match entry {
            None => Value::Null,
            Some(usage) => json!({
                "h5": json_number(usage.h5),
                "d7": json_number(usage.d7),
                "level": usage.level.as_str(),
            }),
        };
        map.insert(name.clone(), val);
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};
    use term_core::Registry;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("term-mod-usage-{tag}-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write_usage(&self, h5: f64, d7: f64) {
            let payload = json!({
                "rate_limits": {
                    "five_hour": { "used_percentage": h5, "resets_at": 1_800_000_000 },
                    "seven_day": { "used_percentage": d7, "resets_at": 1_800_100_000 }
                }
            });
            let tmp = self.0.join("usage-last.json.tmp");
            fs::write(&tmp, payload.to_string()).unwrap();
            fs::rename(&tmp, self.0.join("usage-last.json")).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn publish_events(effects: &[Effect]) -> Vec<&BusEvent> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Publish(ev) => Some(ev),
                _ => None,
            })
            .collect()
    }

    fn notify_count(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, Effect::Notify { .. }))
            .count()
    }

    fn sync_until(
        module: &mut UsageModule,
        make_waker: impl Fn() -> Waker,
        mut ready: impl FnMut(&[Effect]) -> bool,
    ) -> Vec<Effect> {
        let sync = BusEvent {
            name: "app.sync".into(),
            payload: Value::Null,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut cx = Ctx::new(None, false, make_waker());
            module.on_bus(&sync, &mut cx);
            let effects = cx.take_effects();
            if ready(&effects) {
                return effects;
            }
            assert!(Instant::now() < deadline, "timed out waiting for app.sync");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn missing_and_corrupt_files_report_null_and_ignore_other_files() {
        let missing_dir = TempDir::new("missing");
        let corrupt_dir = TempDir::new("corrupt");
        let valid_dir = TempDir::new("valid");
        let poisoned_creds = json!({
            "rate_limits": {
                "five_hour": { "used_percentage": 99 },
                "seven_day": { "used_percentage": 99 }
            }
        })
        .to_string();
        fs::write(missing_dir.path().join("credentials.json"), &poisoned_creds).unwrap();
        fs::write(valid_dir.path().join("credentials.json"), &poisoned_creds).unwrap();
        fs::write(corrupt_dir.path().join("usage-last.json"), "{not json").unwrap();
        valid_dir.write_usage(10.0, 20.0);

        let wakes = Arc::new(AtomicUsize::new(0));
        let make_waker = || {
            let wakes = wakes.clone();
            Waker::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };

        let mut module = UsageModule::default();
        let mut cx = Ctx::new(None, false, make_waker());
        module.start(
            &json!({
                "accounts": {
                    "alpha": missing_dir.path().to_string_lossy(),
                    "beta": corrupt_dir.path().to_string_lossy(),
                    "gamma": valid_dir.path().to_string_lossy(),
                }
            }),
            &mut cx,
        );
        assert!(cx.take_effects().is_empty());

        let effects = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert!(wakes.load(Ordering::SeqCst) >= 1);
        let pubs = publish_events(&effects);
        assert_eq!(pubs.len(), 1);
        assert_eq!(pubs[0].name, "usage.changed");
        assert_eq!(
            pubs[0].payload,
            json!({
                "alpha": null,
                "beta": null,
                "gamma": { "h5": 10, "d7": 20, "level": "ok" },
            })
        );
        assert_eq!(notify_count(&effects), 0);
    }

    #[test]
    fn thresholds_map_to_ok_warn_over_and_notify_only_on_crossing() {
        let dir = TempDir::new("thresholds");
        dir.write_usage(34.0, 61.0);

        let wakes = Arc::new(AtomicUsize::new(0));
        let make_waker = || {
            let wakes = wakes.clone();
            Waker::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };

        let mut module = UsageModule::with_poll_interval(Duration::from_millis(20));
        let mut reg = Registry::default();
        module.register(&mut reg.for_module(0, "usage"));
        assert_eq!(reg.subscribers("app.sync").collect::<Vec<_>>(), [0]);

        let cfg = json!({
            "accounts": { "main": dir.path().to_string_lossy() },
            "warn": 75,
            "over": 90
        });
        let mut cx = Ctx::new(None, false, make_waker());
        module.start(&cfg, &mut cx);
        assert!(cx.take_effects().is_empty());

        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(
            publish_events(&eff)[0].payload,
            json!({ "main": { "h5": 34, "d7": 61, "level": "ok" } })
        );
        assert_eq!(notify_count(&eff), 0);

        dir.write_usage(76.0, 61.0);
        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(
            publish_events(&eff)[0].payload,
            json!({ "main": { "h5": 76, "d7": 61, "level": "warn" } })
        );
        assert_eq!(notify_count(&eff), 0);

        let wakes_before = wakes.load(Ordering::SeqCst);
        dir.write_usage(76.0, 61.0);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(wakes.load(Ordering::SeqCst), wakes_before);
        let mut cx = Ctx::new(None, false, make_waker());
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut cx,
        );
        assert!(cx.take_effects().is_empty());

        dir.write_usage(91.0, 62.0);
        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(
            publish_events(&eff)[0].payload,
            json!({ "main": { "h5": 91, "d7": 62, "level": "over" } })
        );
        assert_eq!(notify_count(&eff), 1);
        assert!(matches!(
            eff.iter().find(|e| matches!(e, Effect::Notify { .. })),
            Some(Effect::Notify { title, body, slot: None })
                if title.contains("main") && body.contains("91") && body.contains("62")
        ));

        dir.write_usage(96.0, 63.0);
        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(publish_events(&eff).len(), 1);
        assert_eq!(notify_count(&eff), 0);

        dir.write_usage(20.0, 63.0);
        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(
            publish_events(&eff)[0].payload,
            json!({ "main": { "h5": 20, "d7": 63, "level": "ok" } })
        );
        assert_eq!(notify_count(&eff), 0);

        dir.write_usage(92.0, 63.0);
        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(notify_count(&eff), 1);
    }

    #[test]
    fn default_thresholds_and_reloads_keep_single_watcher_and_drop_stops_thread() {
        let dir = TempDir::new("defaults");
        dir.write_usage(80.0, 95.0);

        let wakes = Arc::new(AtomicUsize::new(0));
        let token = Arc::new(());
        let make_waker = || {
            let wakes = wakes.clone();
            let guard = token.clone();
            Waker::new(move || {
                let _keep = &guard;
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };

        let mut module = UsageModule::with_poll_interval(Duration::from_secs(60));
        let cfg = json!({
            "accounts": { "main": dir.path().to_string_lossy() }
        });
        {
            let mut cx = Ctx::new(None, false, make_waker());
            module.start(&cfg, &mut cx);
        }
        assert_eq!(Arc::strong_count(&token) - 1, 1);

        let eff = sync_until(&mut module, make_waker, |eff| {
            !publish_events(eff).is_empty()
        });
        assert_eq!(
            publish_events(&eff)[0].payload,
            json!({ "main": { "h5": 80, "d7": 95, "level": "over" } })
        );
        assert_eq!(notify_count(&eff), 1);

        {
            let mut cx = Ctx::new(None, false, make_waker());
            module.start(&cfg, &mut cx);
            assert!(cx.take_effects().is_empty());
        }
        assert_eq!(Arc::strong_count(&token) - 1, 1);

        dir.write_usage(80.0, 94.9);
        for warn in 75..=79 {
            let mut cx = Ctx::new(None, false, make_waker());
            module.start(
                &json!({
                    "accounts": { "main": dir.path().to_string_lossy() },
                    "warn": warn,
                    "over": 95
                }),
                &mut cx,
            );
            drop(cx);
            assert_eq!(Arc::strong_count(&token) - 1, 1);
        }
        let eff = sync_until(&mut module, make_waker, |eff| {
            publish_events(eff)
                .first()
                .is_some_and(|ev| ev.payload["main"]["level"] == json!("warn"))
        });
        assert_eq!(
            publish_events(&eff)[0].payload["main"]["level"],
            json!("warn")
        );
        assert_eq!(notify_count(&eff), 0);

        let started = Instant::now();
        drop(module);
        assert_eq!(Arc::strong_count(&token) - 1, 0);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn registers_usage_panel_and_usage_open_dispatches_overlay() {
        let mut module = UsageModule::default();
        let mut reg = Registry::default();
        module.register(&mut reg.for_module(0, "usage"));
        assert_eq!(reg.component_owner("usage-panel"), Some(0));
        assert_eq!(reg.command_owner("usage.open"), Some(0));
        assert!(!reg.tokens.iter().any(|t| t.name.starts_with("usage.")));
        assert!(reg.tokens.iter().any(|t| t.name == "chart.up"));
        assert!(reg.tokens.iter().any(|t| t.name == "chart.down"));

        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        assert!(module.create("usage-panel", &json!({}), &mut cx).is_some());
        assert!(module.create("unknown", &json!({}), &mut cx).is_none());

        let cmd = Command::parse("usage.open").unwrap();
        module.command(&cmd, &mut cx).unwrap();
        let effects = cx.take_effects();
        assert_eq!(
            effects,
            vec![Effect::Run(Command {
                name: "layout.overlay".into(),
                args: vec!["usage-panel".into()],
            })]
        );

        let bad = Command::parse("usage.open extra").unwrap();
        assert!(module.command(&bad, &mut cx).is_err());
    }
}
