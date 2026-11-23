use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecursiveMode, Watcher};
use serde_json::{Map, Value, json};
use term_core::{BusEvent, Command, Ctx, Effect, Module, ModuleRegistry, SlotId};

const COLLISION_SCAN_INTERVAL: Duration = Duration::from_secs(3);
const GIT_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_WORKTREE_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_OUTPUT_LIMIT: usize = 1024 * 1024;
const DEFAULT_PROGRAM: &str = "claude";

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
    repo: Option<GitRepo>,
    ci: Option<CiStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GitRepo {
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    head_ref: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CiStatus {
    ok: bool,
    failed: Option<String>,
    ts: u64,
    stale: bool,
}

#[derive(Clone, Copy, Debug)]
struct PaneLocation {
    shell: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Collision {
    path: String,
    slots: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentsConfig {
    accounts: BTreeMap<String, PathBuf>,
    program: String,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            accounts: BTreeMap::new(),
            program: DEFAULT_PROGRAM.to_owned(),
        }
    }
}

impl AgentsConfig {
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
        let program = config
            .get("program")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_PROGRAM)
            .to_owned();
        Self { accounts, program }
    }

    fn account_dir(&self, name: &str) -> Result<&PathBuf, String> {
        self.accounts.get(name).ok_or_else(|| {
            if self.accounts.is_empty() {
                format!("unknown account {name:?}; no accounts configured")
            } else {
                let valid = self
                    .accounts
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("unknown account {name:?}; valid accounts: {valid}")
            }
        })
    }
}

#[derive(Default)]
struct Shared {
    panes: BTreeMap<u64, Pane>,
    locations: HashMap<u64, PaneLocation>,
    focused_slot: Option<u64>,
    collisions: Vec<Collision>,
    pending: Option<Value>,
    pending_notifications: Vec<Collision>,
    pending_commands: Vec<Command>,
    pending_errors: Vec<(String, String)>,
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
    config: AgentsConfig,
    waker: Option<term_core::Waker>,
    monitor: Option<Monitor>,
    workers: Vec<JoinHandle<()>>,
}

impl Drop for AgentsModule {
    fn drop(&mut self) {
        self.monitor.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Module for AgentsModule {
    fn name(&self) -> &'static str {
        "agents"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.command("agents.next-waiting", "Focus the next waiting agent");
        reg.command("agents.reply", "Send a reply to an agent pane");
        reg.command("agents.launch", "Launch an agent in a branch worktree");
        reg.command("agents.resume", "Resume an agent session for an account");
        reg.token("agents.account", Some("ui.muted"));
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
        self.config = AgentsConfig::from_value(config);
        self.waker = Some(cx.waker());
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
            "agents.launch" => self.launch(&cmd.args, cx),
            "agents.resume" => self.resume(&cmd.args, cx),
            _ => Err(format!("unknown agents command: {}", cmd.name)),
        }
    }

    fn on_bus(&mut self, ev: &BusEvent, cx: &mut Ctx) {
        match ev.name.as_str() {
            "layout.changed" => self.layout_changed(&ev.payload, cx),
            "app.sync" => {
                let (payload, notifications, commands, errors) = {
                    let mut shared = self
                        .shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    (
                        shared.pending.take(),
                        std::mem::take(&mut shared.pending_notifications),
                        std::mem::take(&mut shared.pending_commands),
                        std::mem::take(&mut shared.pending_errors),
                    )
                };
                if let Some(payload) = payload {
                    cx.publish("agents.state", payload);
                }
                for cmd in commands {
                    cx.run(cmd);
                }
                for (title, body) in errors {
                    cx.effect(Effect::Notify {
                        title,
                        body,
                        slot: None,
                    });
                }
                for collision in notifications {
                    cx.effect(Effect::Notify {
                        title: "Colisión de cambios".into(),
                        body: format!(
                            "{} · paneles {}",
                            collision.path,
                            collision
                                .slots
                                .iter()
                                .map(u64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        slot: collision.slots.first().copied().map(SlotId),
                    });
                }
            }
            _ => {}
        }
    }
}

impl AgentsModule {
    fn layout_changed(&mut self, payload: &Value, cx: &mut Ctx) {
        let (locations, focused_slot) = parse_layout(payload);
        let changed = {
            let mut shared = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            shared.locations = locations;
            shared.focused_slot = focused_slot;
            let allowed: BTreeSet<_> = shared.locations.keys().copied().collect();
            let previous = shared.panes.clone();
            let previous_collisions = shared.collisions.clone();
            shared.panes.retain(|slot, _| allowed.contains(slot));
            shared
                .collisions
                .retain(|collision| collision.slots.iter().all(|slot| allowed.contains(slot)));
            let current_collisions = shared.collisions.clone();
            shared
                .pending_notifications
                .retain(|collision| collision.slots.iter().all(|slot| allowed.contains(slot)));
            if shared.panes != previous || current_collisions != previous_collisions {
                shared.pending = None;
                Some(state_payload(&shared.panes, &shared.collisions))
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

    fn launch(&mut self, args: &[String], cx: &mut Ctx) -> Result<(), String> {
        if args.len() != 3 {
            return Err("usage: agents.launch <account> <repo> <branch>".into());
        }
        let account = &args[0];
        let account_dir = self.config.account_dir(account)?.clone();
        let repo = resolve_repo_path(&args[1])?;
        if !repo.is_dir() || common_dir_from_metadata(&repo).is_none() {
            return Err(format!("not a git repository: {}", repo.display()));
        }
        let branch = args[2].clone();
        validate_branch_name(&branch)?;
        let wt_path = worktree_target(&repo, &branch)?;
        if wt_path.exists() && !wt_path.is_dir() {
            return Err(format!(
                "worktree target is not a directory: {}",
                wt_path.display()
            ));
        }

        self.workers.retain(|worker| !worker.is_finished());
        let shared = self.shared.clone();
        let waker = self.waker.clone().unwrap_or_else(|| cx.waker());
        let account = account.clone();
        let program = self.config.program.clone();
        let worker = thread::Builder::new()
            .name("agents-launch".into())
            .spawn(move || {
                match ensure_launch_worktree(&repo, &wt_path, &branch) {
                    Ok(()) => {
                        let cmd = tab_new_shell_command(
                            &wt_path,
                            &account_dir,
                            &program,
                            None,
                            &format!("{account} · {branch}"),
                        );
                        shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .pending_commands
                            .push(cmd);
                    }
                    Err(err) => {
                        shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .pending_errors
                            .push(("Error al lanzar agente".into(), err));
                    }
                }
                waker.wake();
            })
            .map_err(|err| format!("cannot spawn launch worker: {err}"))?;
        self.workers.push(worker);
        Ok(())
    }

    fn resume(&self, args: &[String], cx: &mut Ctx) -> Result<(), String> {
        if args.is_empty() || args.len() > 2 {
            return Err("usage: agents.resume <account> [repo]".into());
        }
        let account = &args[0];
        let account_dir = self.config.account_dir(account)?;
        let cwd = match args.get(1) {
            Some(repo) => {
                let path = resolve_repo_path(repo)?;
                if !path.is_dir() {
                    return Err(format!("directory does not exist: {}", path.display()));
                }
                path
            }
            None => self
                .focused_cwd()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))),
        };
        cx.run(tab_new_shell_command(
            &cwd,
            account_dir,
            &self.config.program,
            Some(&["--resume"]),
            &format!("{account} · resume"),
        ));
        Ok(())
    }

    fn focused_cwd(&self) -> Option<PathBuf> {
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let slot = shared.focused_slot?;
        let cwd = shared.panes.get(&slot)?.cwd.as_deref()?;
        let path = PathBuf::from(cwd);
        path.is_dir().then_some(path)
    }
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

fn resolve_repo_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("repository path cannot be empty".into());
    }
    let path = expand_home(raw);
    std::path::absolute(&path).map_err(|err| format!("invalid path {}: {err}", path.display()))
}

fn validate_branch_name(branch: &str) -> Result<(), String> {
    let valid = !branch.is_empty()
        && branch != "@"
        && !branch.starts_with(['-', '/', '.'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("//")
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '\\' | '~' | '^' | ':' | '?' | '*' | '[')
        })
        && branch.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
        });
    if valid {
        Ok(())
    } else {
        Err(format!("invalid branch name: {branch:?}"))
    }
}

fn worktree_target(repo: &Path, branch: &str) -> Result<PathBuf, String> {
    let base = if repo.file_name().is_some() {
        repo.to_path_buf()
    } else {
        fs::canonicalize(repo).map_err(|e| format!("invalid repository {}: {e}", repo.display()))?
    };
    let parent = base
        .parent()
        .ok_or_else(|| format!("cannot place worktree next to {}", base.display()))?;
    let name = base
        .file_name()
        .ok_or_else(|| format!("invalid repository path {}", base.display()))?;
    Ok(parent
        .join(format!("{}-wt", name.to_string_lossy()))
        .join(branch))
}

fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let raw = run_git(dir, &["rev-parse", "--git-common-dir"])?;
    let common = std::str::from_utf8(&raw).ok()?.trim();
    canonical_git_path(dir, Path::new(common))
}

fn ensure_launch_worktree(repo: &Path, wt_path: &Path, branch: &str) -> Result<(), String> {
    if wt_path.is_dir() {
        let repo_common = git_common_dir(repo)
            .ok_or_else(|| format!("cannot inspect git repo {}", repo.display()))?;
        if git_common_dir(wt_path) != Some(repo_common) {
            return Err(format!(
                "existing directory is not a worktree of {}: {}",
                repo.display(),
                wt_path.display()
            ));
        }
        let current_branch = run_git(wt_path, &["branch", "--show-current"])
            .and_then(|out| String::from_utf8(out).ok())
            .map(|out| out.trim().to_owned());
        if current_branch.as_deref() != Some(branch) {
            return Err(format!(
                "existing worktree {} is not on branch {branch}",
                wt_path.display()
            ));
        }
        return Ok(());
    }
    if wt_path.exists() {
        return Err(format!(
            "worktree target is not a directory: {}",
            wt_path.display()
        ));
    }
    let ref_name = format!("refs/heads/{branch}");
    let branch_exists = run_git_command(
        repo,
        &["show-ref", "--verify", "--quiet", &ref_name],
        GIT_TIMEOUT,
    )
    .ok_or_else(|| format!("git show-ref failed for {branch}"))?
    .0;
    let wt_str = wt_path
        .to_str()
        .ok_or_else(|| format!("non-UTF-8 worktree path {}", wt_path.display()))?;
    let added = if branch_exists {
        run_git_command(
            repo,
            &["worktree", "add", wt_str, branch],
            GIT_WORKTREE_TIMEOUT,
        )
    } else {
        run_git_command(
            repo,
            &["worktree", "add", wt_str, "-b", branch],
            GIT_WORKTREE_TIMEOUT,
        )
    };
    if added.is_some_and(|(ok, _)| ok) {
        Ok(())
    } else {
        Err(format!("git worktree add failed for {wt_str}"))
    }
}

fn tab_new_shell_command(
    cwd: &Path,
    account_dir: &Path,
    program: &str,
    args: Option<&[&str]>,
    title: &str,
) -> Command {
    let mut payload = Map::new();
    payload.insert("cwd".into(), json!(cwd.to_string_lossy().into_owned()));
    payload.insert(
        "env".into(),
        json!({
            "CLAUDE_CONFIG_DIR": account_dir.to_string_lossy().into_owned(),
        }),
    );
    payload.insert("program".into(), json!(program));
    if let Some(args) = args {
        payload.insert("args".into(), json!(args));
    }
    payload.insert("title".into(), json!(title));
    Command::new(
        "tab.new",
        vec!["shell".into(), Value::Object(payload).to_string()],
    )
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
            let dir = fs::canonicalize(&dir).unwrap_or(dir);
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
            let mut ci_watches = BTreeSet::new();
            reconcile_ci_watches(&mut watcher, &shared, &mut ci_watches);
            let mut next_scan = Instant::now() + COLLISION_SCAN_INTERVAL;
            while !thread_stop.load(std::sync::atomic::Ordering::SeqCst) {
                let wait = next_scan.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(_) if thread_stop.load(std::sync::atomic::Ordering::SeqCst) => break,
                    Ok(Ok(event)) if matches!(event.kind, EventKind::Access(_)) => {}
                    Ok(Ok(event)) => {
                        let synthetic = event.paths.is_empty();
                        if synthetic
                            || event
                                .paths
                                .iter()
                                .any(|path| path.parent() == Some(dir.as_path()))
                        {
                            update_from_dir(&dir, &shared, &waker);
                        }
                        reconcile_ci_watches(&mut watcher, &shared, &mut ci_watches);
                        let roots = changed_repo_roots(&event, &shared);
                        if !roots.is_empty() {
                            refresh_ci_status(&shared, &waker, &roots);
                            reconcile_ci_watches(&mut watcher, &shared, &mut ci_watches);
                        }
                    }
                    Ok(Err(_)) => eprintln!("mod-agents: state watch failed"),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        update_collisions(&shared, &waker);
                        next_scan = Instant::now() + COLLISION_SCAN_INTERVAL;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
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

fn changed_repo_roots(event: &Event, shared: &Arc<Mutex<Shared>>) -> BTreeSet<PathBuf> {
    let roots: BTreeSet<_> = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .panes
        .values()
        .filter_map(|pane| pane.repo.clone())
        .collect();
    roots
        .into_iter()
        .filter(|repo| {
            let result = repo.root.join("target/ci/result.json");
            let target = repo.root.join("target");
            let ci_dir = target.join("ci");
            let head = repo.git_dir.join("HEAD");
            let packed_refs = repo.common_dir.join("packed-refs");
            let refs_dir = repo.common_dir.join("refs");
            event.paths.iter().any(|path| {
                path == &result
                    || path == &target
                    || path == &ci_dir
                    || path == &head
                    || path == &packed_refs
                    || repo.head_ref.as_ref().is_some_and(|reference| {
                        path == reference
                            || (path.starts_with(&refs_dir) && reference.starts_with(path))
                    })
            })
        })
        .map(|repo| repo.root)
        .collect()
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
        state.pending = Some(state_payload(&state.panes, &state.collisions));
        drop(state);
        waker.wake();
    }
}

fn reconcile_ci_watches(
    watcher: &mut notify::RecommendedWatcher,
    shared: &Arc<Mutex<Shared>>,
    watched: &mut BTreeSet<PathBuf>,
) {
    let repos: BTreeSet<_> = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .panes
        .values()
        .filter_map(|pane| pane.repo.clone())
        .collect();
    let desired: BTreeSet<_> = repos
        .into_iter()
        .flat_map(|repo| {
            let mut dirs = repo_watch_dirs(&repo);
            dirs.insert(ci_watch_dir(&repo.root));
            dirs
        })
        .collect();
    for dir in watched.difference(&desired).cloned().collect::<Vec<_>>() {
        let _ = watcher.unwatch(&dir);
        watched.remove(&dir);
    }
    for dir in desired.difference(watched).cloned().collect::<Vec<_>>() {
        if watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
            watched.insert(dir);
        }
    }
}

fn repo_watch_dirs(repo: &GitRepo) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::from([repo.git_dir.clone(), repo.common_dir.clone()]);
    if let Some(mut dir) = repo.head_ref.as_deref().and_then(Path::parent) {
        while !dir.exists() && dir != repo.common_dir {
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent;
        }
        dirs.insert(dir.to_path_buf());
    }
    dirs
}

fn ci_watch_dir(root: &Path) -> PathBuf {
    if root.join("target/ci").is_dir() {
        root.join("target/ci")
    } else if root.join("target").is_dir() {
        root.join("target")
    } else {
        root.to_path_buf()
    }
}

fn refresh_ci_status(
    shared: &Arc<Mutex<Shared>>,
    waker: &term_core::Waker,
    roots: &BTreeSet<PathBuf>,
) {
    let previous = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .panes
        .clone();
    let mut statuses = BTreeMap::new();
    let mut panes = previous.clone();
    for pane in panes.values_mut() {
        if let Some(repo) = pane.repo.as_mut().filter(|repo| roots.contains(&repo.root)) {
            repo.head_ref = read_head_ref(&repo.git_dir, &repo.common_dir);
            let status = statuses
                .entry(repo.root.clone())
                .or_insert_with(|| read_ci_status(repo));
            pane.ci = status.clone();
        }
    }
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next_payload = state_payload(&panes, &state.collisions);
    let prev_payload = state_payload(&state.panes, &state.collisions);
    state.panes = panes;
    if next_payload == prev_payload {
        return;
    }
    state.pending = Some(next_payload);
    drop(state);
    waker.wake();
}

fn read_ci_status(repo: &GitRepo) -> Option<CiStatus> {
    let value: Value =
        serde_json::from_slice(&fs::read(repo.root.join("target/ci/result.json")).ok()?).ok()?;
    let head = run_git(&repo.root, &["rev-parse", "HEAD"])?;
    let head = std::str::from_utf8(&head).ok()?.trim();
    let dirty = value.get("dirty")?.as_bool()?;
    Some(CiStatus {
        ok: value.get("ok")?.as_bool()?,
        failed: match value.get("failed")? {
            Value::Null => None,
            Value::String(failed) => Some(failed.clone()),
            _ => return None,
        },
        ts: value.get("ts")?.as_u64()?,
        stale: value.get("sha")?.as_str()? != head || dirty,
    })
}

fn update_collisions(shared: &Arc<Mutex<Shared>>, waker: &term_core::Waker) {
    let panes = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .panes
        .clone();
    let mut next = scan_collisions(&panes);
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    next.retain(|collision| {
        collision.slots.iter().all(|slot| {
            state.locations.contains_key(slot)
                && panes
                    .get(slot)
                    .zip(state.panes.get(slot))
                    .is_some_and(|(scanned, current)| {
                        scanned.agent == current.agent && scanned.cwd == current.cwd
                    })
        })
    });
    if state.collisions == next {
        return;
    }
    let previous: BTreeSet<_> = state.collisions.iter().cloned().collect();
    state
        .pending_notifications
        .retain(|collision| next.contains(collision));
    state.pending_notifications.extend(
        next.iter()
            .filter(|collision| !previous.contains(*collision))
            .cloned(),
    );
    state.collisions = next;
    state.pending = Some(state_payload(&state.panes, &state.collisions));
    drop(state);
    waker.wake();
}

fn scan_collisions(panes: &BTreeMap<u64, Pane>) -> Vec<Collision> {
    scan_collisions_with(panes, run_git)
}

fn scan_collisions_with(
    panes: &BTreeMap<u64, Pane>,
    mut run: impl FnMut(&Path, &[&str]) -> Option<Vec<u8>>,
) -> Vec<Collision> {
    let mut candidates: BTreeMap<PathBuf, Vec<(u64, PathBuf)>> = BTreeMap::new();
    for (slot, pane) in panes {
        if pane.agent.as_deref().is_none_or(str::is_empty) {
            continue;
        }
        let Some(cwd) = pane.cwd.as_deref().filter(|cwd| !cwd.is_empty()) else {
            continue;
        };
        let cwd = PathBuf::from(cwd);
        let Some(common_dir) = common_dir_from_metadata(&cwd) else {
            continue;
        };
        candidates.entry(common_dir).or_default().push((*slot, cwd));
    }

    let mut collisions = BTreeSet::new();
    for worktrees in candidates.values().filter(|group| group.len() > 1) {
        let mut repos: BTreeMap<PathBuf, BTreeMap<Vec<u8>, Vec<u64>>> = BTreeMap::new();
        let mut resolved = BTreeMap::new();
        for (slot, cwd) in worktrees {
            let Some(metadata) = run(cwd, &["rev-parse", "--show-toplevel", "--git-common-dir"])
            else {
                continue;
            };
            let mut lines = metadata.split(|byte| *byte == b'\n');
            let (Some(root), Some(common)) = (lines.next(), lines.next()) else {
                continue;
            };
            let (Ok(root), Ok(common)) = (std::str::from_utf8(root), std::str::from_utf8(common))
            else {
                continue;
            };
            let (Some(root), Some(common)) = (
                canonical_git_path(cwd, Path::new(root.trim())),
                canonical_git_path(cwd, Path::new(common.trim())),
            ) else {
                continue;
            };
            resolved.insert(*slot, (root.clone(), common.clone()));
            repos.entry(common).or_default();
        }
        let mut status_by_root = BTreeMap::new();
        for (slot, (root, common)) in resolved {
            if !status_by_root.contains_key(&root) {
                let status = run(
                    &root,
                    &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
                )
                .and_then(|output| parse_status_paths(&output));
                status_by_root.insert(root.clone(), status);
            }
            let Some(paths) = status_by_root.get(&root).and_then(Option::as_ref) else {
                continue;
            };
            for path in paths {
                repos
                    .entry(common.clone())
                    .or_default()
                    .entry(path.clone())
                    .or_default()
                    .push(slot);
            }
        }
        for paths in repos.values_mut() {
            for (path, slots) in paths.iter_mut() {
                slots.sort_unstable();
                slots.dedup();
                if slots.len() > 1 {
                    collisions.insert(Collision {
                        path: String::from_utf8_lossy(path).into_owned(),
                        slots: slots.clone(),
                    });
                }
            }
        }
    }
    collisions.into_iter().collect()
}

fn common_dir_from_metadata(cwd: &Path) -> Option<PathBuf> {
    let mut current = fs::canonicalize(cwd).ok()?;
    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            let common = read_common_dir(&dot_git).unwrap_or_else(|| dot_git.clone());
            return canonical_git_path(&dot_git, &common);
        }
        if dot_git.is_file() {
            let pointer = fs::read_to_string(&dot_git).ok()?;
            let git_dir = pointer.trim().strip_prefix("gitdir:")?.trim();
            let git_dir = canonical_git_path(&current, Path::new(git_dir))?;
            let common = read_common_dir(&git_dir).unwrap_or_else(|| git_dir.clone());
            return canonical_git_path(&git_dir, &common);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn read_common_dir(git_dir: &Path) -> Option<PathBuf> {
    let value = fs::read_to_string(git_dir.join("commondir")).ok()?;
    Some(PathBuf::from(value.trim()))
}

fn canonical_git_path(base: &Path, path: &Path) -> Option<PathBuf> {
    if path.is_absolute() {
        fs::canonicalize(path).ok()
    } else {
        fs::canonicalize(base.join(path)).ok()
    }
}

fn parse_status_paths(output: &[u8]) -> Option<BTreeSet<Vec<u8>>> {
    if output.len() > GIT_OUTPUT_LIMIT {
        return None;
    }
    let mut paths = BTreeSet::new();
    let mut fields = output.split(|byte| *byte == 0);
    while let Some(record) = fields.next() {
        if record.len() < 4 || record[2] != b' ' {
            continue;
        }
        let status = &record[..2];
        paths.insert(record[3..].to_vec());
        if status.iter().any(|byte| matches!(byte, b'R' | b'C'))
            && let Some(previous) = fields.next().filter(|path| !path.is_empty())
        {
            paths.insert(previous.to_vec());
        }
    }
    Some(paths)
}

fn run_git_command(cwd: &Path, args: &[&str], timeout: Duration) -> Option<(bool, Vec<u8>)> {
    let mut command = ProcessCommand::new("git");
    command
        .arg("-C")
        .arg(cwd)
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.untrackedCache=false")
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
    ] {
        command.env_remove(key);
    }
    run_with_timeout(command, timeout, GIT_OUTPUT_LIMIT)
}

fn run_git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let (ok, stdout) = run_git_command(cwd, args, GIT_TIMEOUT)?;
    ok.then_some(stdout)
}

fn run_with_timeout(
    mut command: ProcessCommand,
    timeout: Duration,
    output_limit: usize,
) -> Option<(bool, Vec<u8>)> {
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let mut stdout = stdout.take(output_limit.saturating_add(1) as u64);
        stdout.read_to_end(&mut output).ok()?;
        Some(output)
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = reader.join().ok()??;
                if output.len() <= output_limit {
                    return Some((status.success(), output));
                }
                return None;
            }
            Ok(None) if started.elapsed() < timeout => {
                thread::sleep(Duration::from_millis(10));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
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
    let mut status_cache = BTreeMap::new();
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
                let pane = with_ci(pane, previous.get(&slot), &mut status_cache);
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
        repo: None,
        ci: None,
    })
}

fn with_ci(
    mut pane: Pane,
    previous: Option<&Pane>,
    status_cache: &mut BTreeMap<PathBuf, Option<CiStatus>>,
) -> Pane {
    if let Some(previous) = previous.filter(|previous| pane_source_eq(&pane, previous)) {
        pane.repo = previous.repo.clone();
        pane.ci = previous.ci.clone();
        return pane;
    }
    pane.repo = pane
        .cwd
        .as_deref()
        .and_then(|cwd| resolve_git_repo(Path::new(cwd)));
    pane.ci = pane.repo.as_ref().and_then(|repo| {
        status_cache
            .entry(repo.root.clone())
            .or_insert_with(|| read_ci_status(repo))
            .clone()
    });
    pane
}

fn pane_source_eq(left: &Pane, right: &Pane) -> bool {
    left.cwd == right.cwd
}

fn resolve_git_repo(cwd: &Path) -> Option<GitRepo> {
    let common_dir = common_dir_from_metadata(cwd)?;
    let metadata = run_git(cwd, &["rev-parse", "--show-toplevel", "--absolute-git-dir"])?;
    let mut lines = metadata.split(|byte| *byte == b'\n');
    let (Some(root), Some(git_dir)) = (lines.next(), lines.next()) else {
        return None;
    };
    let (Ok(root), Ok(git_dir)) = (std::str::from_utf8(root), std::str::from_utf8(git_dir)) else {
        return None;
    };
    let root = fs::canonicalize(root.trim()).ok()?;
    let git_dir = fs::canonicalize(git_dir.trim()).ok()?;
    let head_ref = read_head_ref(&git_dir, &common_dir);
    Some(GitRepo {
        root,
        git_dir,
        common_dir,
        head_ref,
    })
}

fn read_head_ref(git_dir: &Path, common_dir: &Path) -> Option<PathBuf> {
    fs::read_to_string(git_dir.join("HEAD"))
        .ok()
        .and_then(|head| head.trim().strip_prefix("ref: ").map(str::to_owned))
        .map(|reference| common_dir.join(reference))
}

fn parse_layout(payload: &Value) -> (HashMap<u64, PaneLocation>, Option<u64>) {
    let Some(tabs) = payload.get("tabs").and_then(Value::as_array) else {
        return (HashMap::new(), None);
    };
    let mut locations = HashMap::new();
    let mut focused = None;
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
            if pane.get("focused").and_then(Value::as_bool) == Some(true) {
                focused = Some(slot);
            }
            locations.insert(
                slot,
                PaneLocation {
                    shell: kind == "shell",
                },
            );
        }
    }
    (locations, focused)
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

fn state_payload(panes: &BTreeMap<u64, Pane>, collisions: &[Collision]) -> Value {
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
            if let Some(ci) = &pane.ci {
                let mut ci_value = json!({
                    "ok": ci.ok,
                    "failed": ci.failed,
                    "ts": ci.ts,
                });
                if ci.stale {
                    ci_value["stale"] = json!(true);
                }
                value.insert("ci".into(), ci_value);
            }
            (slot.to_string(), Value::Object(value))
        })
        .collect();
    json!({
        "panes": values,
        "waiting": ordered_waiting(panes),
        "collisions": collisions
            .iter()
            .map(|collision| json!({"path": collision.path, "slots": collision.slots}))
            .collect::<Vec<_>>(),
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
        fs::canonicalize(path).unwrap()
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

    fn agent_pane(cwd: &Path) -> Pane {
        Pane {
            agent: Some("claude".into()),
            account: None,
            model: None,
            effort: None,
            context_pct: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            branch: None,
            state: "working".into(),
            since: 1,
            repo: None,
            ci: None,
        }
    }

    fn git(cwd: &Path, args: &[&str]) -> Vec<u8> {
        run_git(cwd, args).expect("git command should complete")
    }

    fn git_repo() -> (PathBuf, String) {
        let root = tmp();
        git(&root, &["init", "--quiet"]);
        git(&root, &["config", "user.name", "Term Test"]);
        git(
            &root,
            &["config", "user.email", "term-test@example.invalid"],
        );
        fs::write(root.join("tracked"), "test\n").unwrap();
        git(&root, &["add", "tracked"]);
        git(&root, &["commit", "--quiet", "-m", "initial"]);
        let head = String::from_utf8(git(&root, &["rev-parse", "HEAD"]))
            .unwrap()
            .trim()
            .to_owned();
        (root, head)
    }

    fn write_ci_result(root: &Path, sha: &str, dirty: bool, ok: bool, failed: Value, ts: u64) {
        let dir = root.join("target/ci");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("result.json"),
            json!({
                "sha": sha,
                "dirty": dirty,
                "ok": ok,
                "failed": failed,
                "ts": ts,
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
        let payload = state_payload(&panes, &[]);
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
            locations: parse_layout(&layout()).0,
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
    fn ci_status_matches_head_marks_stale_and_is_absent_without_result() {
        let (root, head) = git_repo();
        write_ci_result(&root, &head, false, true, Value::Null, 42);
        let repo = resolve_git_repo(&root).unwrap();
        let mut pane = with_ci(agent_pane(&root), None, &mut BTreeMap::new());
        assert_eq!(
            state_payload(&BTreeMap::from([(1, pane.clone())]), &[])["panes"]["1"]["ci"],
            json!({"ok": true, "failed": null, "ts": 42})
        );

        write_ci_result(&root, "different", false, false, json!("test"), 43);
        pane.ci = read_ci_status(&repo);
        assert_eq!(
            state_payload(&BTreeMap::from([(1, pane.clone())]), &[])["panes"]["1"]["ci"],
            json!({"ok": false, "failed": "test", "ts": 43, "stale": true})
        );

        write_ci_result(&root, &head, true, true, Value::Null, 44);
        pane.ci = read_ci_status(&repo);
        assert_eq!(
            state_payload(&BTreeMap::from([(1, pane.clone())]), &[])["panes"]["1"]["ci"]["stale"],
            true
        );
        fs::remove_file(root.join("target/ci/result.json")).unwrap();
        pane.ci = read_ci_status(&repo);
        assert!(
            state_payload(&BTreeMap::from([(1, pane)]), &[])["panes"]["1"]
                .get("ci")
                .is_none()
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unchanged_ci_refresh_does_not_wake() {
        let (root, head) = git_repo();
        write_ci_result(&root, &head, false, true, Value::Null, 42);
        let pane = with_ci(agent_pane(&root), None, &mut BTreeMap::new());
        let shared = Arc::new(Mutex::new(Shared {
            panes: BTreeMap::from([(1, pane)]),
            ..Shared::default()
        }));
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let waker = Waker::new(move || {
            wake_count.fetch_add(1, Ordering::SeqCst);
        });
        refresh_ci_status(&shared, &waker, &BTreeSet::from([root.clone()]));
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn commit_event_marks_ci_stale_without_changing_result_file() {
        let (root, head) = git_repo();
        write_ci_result(&root, &head, false, true, Value::Null, 42);
        let repo = resolve_git_repo(&root).unwrap();
        let pane = with_ci(agent_pane(&root), None, &mut BTreeMap::new());
        let shared = Arc::new(Mutex::new(Shared {
            panes: BTreeMap::from([(1, pane)]),
            ..Shared::default()
        }));
        let result_before = fs::read(root.join("target/ci/result.json")).unwrap();

        fs::write(root.join("new-file"), "next\n").unwrap();
        git(&root, &["add", "new-file"]);
        git(&root, &["commit", "--quiet", "-m", "second"]);
        let reference = repo.head_ref.as_ref().unwrap();
        let event = Event::new(EventKind::Other).add_path(reference.clone());
        let roots = changed_repo_roots(&event, &shared);
        assert_eq!(roots, BTreeSet::from([root.clone()]));

        refresh_ci_status(&shared, &Waker::new(|| {}), &roots);
        assert_eq!(
            state_payload(&shared.lock().unwrap().panes, &[])["panes"]["1"]["ci"]["stale"],
            true
        );
        assert_eq!(
            fs::read(root.join("target/ci/result.json")).unwrap(),
            result_before
        );

        git(&root, &["checkout", "--quiet", "-b", "topic/sub"]);
        let head_event = Event::new(EventKind::Other).add_path(repo.git_dir.join("HEAD"));
        let roots = changed_repo_roots(&head_event, &shared);
        assert_eq!(roots, BTreeSet::from([root.clone()]));
        refresh_ci_status(&shared, &Waker::new(|| {}), &roots);
        let updated_ref = shared.lock().unwrap().panes[&1]
            .repo
            .as_ref()
            .unwrap()
            .head_ref
            .clone()
            .unwrap();
        assert!(updated_ref.ends_with("refs/heads/topic/sub"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn first_ci_result_is_found_when_target_tree_appears_at_once() {
        let (root, head) = git_repo();
        let repo = resolve_git_repo(&root).unwrap();
        let pane = with_ci(agent_pane(&root), None, &mut BTreeMap::new());
        assert_eq!(ci_watch_dir(&root), root);
        let shared = Arc::new(Mutex::new(Shared {
            panes: BTreeMap::from([(1, pane)]),
            ..Shared::default()
        }));
        write_ci_result(&root, &head, false, true, Value::Null, 42);
        assert_eq!(ci_watch_dir(&root), root.join("target/ci"));
        let event = Event::new(EventKind::Other).add_path(root.join("target"));
        let roots = changed_repo_roots(&event, &shared);
        assert_eq!(roots, BTreeSet::from([root.clone()]));

        refresh_ci_status(&shared, &Waker::new(|| {}), &roots);
        assert_eq!(
            state_payload(&shared.lock().unwrap().panes, &[])["panes"]["1"]["ci"]["ts"],
            42
        );
        assert!(repo_watch_dirs(&repo).contains(&repo.git_dir));
        let _ = fs::remove_dir_all(root);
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
            shared.locations = parse_layout(&layout()).0;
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
            shared.locations = parse_layout(&layout()).0;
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

    #[test]
    fn symlink_cwd_collisions_notify_once_publish_and_clear_when_resolved() {
        let root = tmp();
        let repo = root.join("repo");
        let repo_link = root.join("repo-link");
        let second = root.join("second-worktree");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet"]);
        git(&repo, &["config", "user.name", "Term Test"]);
        git(
            &repo,
            &["config", "user.email", "term-test@example.invalid"],
        );
        fs::write(repo.join("shared.rs"), "base\n").unwrap();
        git(&repo, &["add", "shared.rs"]);
        git(&repo, &["commit", "--quiet", "-m", "base"]);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "second",
                second.to_str().unwrap(),
            ],
        );
        assert!(
            std::process::Command::new("ln")
                .args(["-s", repo.to_str().unwrap(), repo_link.to_str().unwrap()])
                .status()
                .unwrap()
                .success()
        );
        fs::write(repo.join("shared.rs"), "main edit\n").unwrap();
        fs::write(second.join("shared.rs"), "second edit\n").unwrap();

        let panes = BTreeMap::from([(1, agent_pane(&repo_link)), (2, agent_pane(&second))]);
        let shared = Arc::new(Mutex::new(Shared {
            panes,
            locations: HashMap::from([
                (1, PaneLocation { shell: true }),
                (2, PaneLocation { shell: true }),
            ]),
            ..Shared::default()
        }));
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let waker = Waker::new(move || {
            wake_count.fetch_add(1, Ordering::SeqCst);
        });
        let mut module = AgentsModule::default();
        module.shared = shared.clone();

        update_collisions(&shared, &waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut cx,
        );
        let effects = cx.take_effects();
        let [
            Effect::Publish(event),
            Effect::Notify {
                slot: Some(SlotId(1)),
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("expected state publish and one notification");
        };
        assert_eq!(
            event.payload["collisions"],
            json!([{"path": "shared.rs", "slots": [1, 2]}])
        );

        update_collisions(&shared, &waker);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut cx,
        );
        assert!(cx.take_effects().is_empty());

        git(&second, &["restore", "shared.rs"]);
        update_collisions(&shared, &waker);
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut cx,
        );
        let effects = cx.take_effects();
        let [Effect::Publish(event)] = effects.as_slice() else {
            panic!("expected collision state to clear");
        };
        assert_eq!(event.payload["collisions"], json!([]));

        fs::write(repo.join("one.rs"), "one\n").unwrap();
        fs::write(second.join("two.rs"), "two\n").unwrap();
        update_collisions(&shared, &waker);
        assert!(shared.lock().unwrap().collisions.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn idle_and_single_pane_per_repository_do_not_launch_git() {
        let root = tmp();
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(first.join(".git")).unwrap();
        fs::create_dir_all(second.join(".git")).unwrap();
        let panes = BTreeMap::from([(1, agent_pane(&first)), (2, agent_pane(&second))]);
        let calls = AtomicUsize::new(0);
        assert!(
            scan_collisions_with(&BTreeMap::new(), |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                None
            })
            .is_empty()
        );
        assert!(
            scan_collisions_with(&panes, |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                None
            })
            .is_empty()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn external_command_timeout_kills_the_child() {
        let mut command = ProcessCommand::new("sh");
        command.args(["-c", "exec sleep 5"]).stdout(Stdio::piped());
        assert!(run_with_timeout(command, Duration::from_millis(50), 32).is_none());
    }

    #[test]
    fn launch_creates_and_reuses_worktree_and_emits_tab_new_via_app_sync() {
        let (repo, _) = git_repo();
        let root = tmp();
        let acct_work = root.join("acct-work");
        let acct_personal = root.join("acct-personal");
        let fake_claude = root.join("fake-claude.sh");
        fs::create_dir_all(&acct_work).unwrap();
        fs::create_dir_all(&acct_personal).unwrap();
        fs::write(&fake_claude, "#!/bin/sh\necho ok\n").unwrap();

        let (wake_tx, wake_rx) = mpsc::channel();
        let waker = Waker::new(move || {
            let _ = wake_tx.send(());
        });
        let mut module = AgentsModule::default();
        module.start(
            &json!({
                "accounts": {
                    "work": acct_work,
                    "personal": acct_personal,
                },
                "program": fake_claude,
            }),
            &mut Ctx::new(None, false, waker),
        );

        let mut cmd_cx = Ctx::new(None, false, Waker::new(|| {}));
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        "feat/new".into(),
                    ],
                ),
                &mut cmd_cx,
            )
            .unwrap();
        assert!(cmd_cx.take_effects().is_empty());
        wake_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let mut sync = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync,
        );
        let effects = sync.take_effects();
        let [Effect::Run(cmd)] = effects.as_slice() else {
            panic!("expected one tab.new command");
        };
        assert_eq!(cmd.name, "tab.new");
        assert_eq!(cmd.args.len(), 2);
        assert_eq!(cmd.args[0], "shell");
        let payload: Value = serde_json::from_str(&cmd.args[1]).unwrap();
        let expected_wt = worktree_target(&repo, "feat/new").unwrap();
        assert!(expected_wt.is_dir());
        assert_eq!(payload["cwd"], expected_wt.to_string_lossy().as_ref());
        assert_eq!(
            payload["env"]["CLAUDE_CONFIG_DIR"],
            acct_work.to_string_lossy().as_ref()
        );
        assert_eq!(payload["program"], fake_claude.to_string_lossy().as_ref());
        assert_eq!(payload["title"], "work · feat/new");
        assert!(payload.get("args").is_none());

        let wt_branch =
            String::from_utf8(git(&expected_wt, &["branch", "--show-current"])).unwrap();
        assert_eq!(wt_branch.trim(), "feat/new");

        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "personal".into(),
                        repo.to_string_lossy().into_owned(),
                        "feat/new".into(),
                    ],
                ),
                &mut cmd_cx,
            )
            .unwrap();
        wake_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut sync = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync,
        );
        let effects = sync.take_effects();
        let [Effect::Run(cmd)] = effects.as_slice() else {
            panic!("expected reused worktree tab.new command");
        };
        let payload: Value = serde_json::from_str(&cmd.args[1]).unwrap();
        assert_eq!(payload["cwd"], expected_wt.to_string_lossy().as_ref());
        assert_eq!(
            payload["env"]["CLAUDE_CONFIG_DIR"],
            acct_personal.to_string_lossy().as_ref()
        );
        assert_eq!(payload["title"], "personal · feat/new");

        git(&repo, &["branch", "feat/existing"]);
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        "feat/existing".into(),
                    ],
                ),
                &mut cmd_cx,
            )
            .unwrap();
        wake_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut sync = Ctx::new(None, false, Waker::new(|| {}));
        module.on_bus(
            &BusEvent {
                name: "app.sync".into(),
                payload: Value::Null,
            },
            &mut sync,
        );
        let effects = sync.take_effects();
        let [Effect::Run(cmd)] = effects.as_slice() else {
            panic!("expected existing-branch worktree tab.new command");
        };
        let payload: Value = serde_json::from_str(&cmd.args[1]).unwrap();
        let existing_wt = worktree_target(&repo, "feat/existing").unwrap();
        assert!(existing_wt.is_dir());
        assert_eq!(payload["cwd"], existing_wt.to_string_lossy().as_ref());

        drop(module);
        let _ = fs::remove_dir_all(
            worktree_target(&repo, "feat/new")
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap(),
        );
        let _ = fs::remove_dir_all(repo);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn launch_rejects_unknown_account_invalid_branch_and_missing_repo_without_creating() {
        let (repo, _) = git_repo();
        let root = tmp();
        let wt_base = repo.parent().unwrap().join(format!(
            "{}-wt",
            repo.file_name().unwrap().to_string_lossy()
        ));
        let mut module = AgentsModule::default();
        module.start(
            &json!({
                "accounts": {
                    "work": root.join("acct-work"),
                    "personal": root.join("acct-personal"),
                },
            }),
            &mut Ctx::new(None, false, Waker::new(|| {})),
        );
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));

        let err = module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "unknown".into(),
                        repo.to_string_lossy().into_owned(),
                        "feat/ok".into(),
                    ],
                ),
                &mut cx,
            )
            .unwrap_err();
        assert!(err.contains("personal") && err.contains("work"));

        for bad_branch in [
            "",
            "../escape",
            "-flag",
            "a..b",
            "bad branch",
            "feat.lock",
            "a/",
        ] {
            assert!(
                module
                    .command(
                        &Command::new(
                            "agents.launch",
                            vec![
                                "work".into(),
                                repo.to_string_lossy().into_owned(),
                                bad_branch.into(),
                            ],
                        ),
                        &mut cx,
                    )
                    .is_err(),
                "expected invalid branch {bad_branch:?} to fail"
            );
        }

        let missing = root.join("missing-repo");
        assert!(
            module
                .command(
                    &Command::new(
                        "agents.launch",
                        vec![
                            "work".into(),
                            missing.to_string_lossy().into_owned(),
                            "feat/ok".into(),
                        ],
                    ),
                    &mut cx,
                )
                .is_err()
        );
        let non_git = root.join("plain-dir");
        fs::create_dir_all(&non_git).unwrap();
        assert!(
            module
                .command(
                    &Command::new(
                        "agents.launch",
                        vec![
                            "work".into(),
                            non_git.to_string_lossy().into_owned(),
                            "feat/ok".into(),
                        ],
                    ),
                    &mut cx,
                )
                .is_err()
        );
        assert!(!wt_base.exists());
        assert!(!root.join("missing-repo-wt").exists());
        assert!(!root.join("plain-dir-wt").exists());

        let _ = fs::remove_dir_all(repo);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resume_targets_explicit_repo_or_focused_pane_cwd_and_validates_account() {
        let root = tmp();
        let explicit_repo = root.join("explicit");
        let focused_repo = root.join("focused");
        let acct_work = root.join("acct-work");
        let acct_personal = root.join("acct-personal");
        let fake_claude = root.join("fake-claude.sh");
        fs::create_dir_all(&explicit_repo).unwrap();
        fs::create_dir_all(&focused_repo).unwrap();

        let mut module = AgentsModule::default();
        module.start(
            &json!({
                "accounts": {
                    "work": acct_work,
                    "personal": acct_personal,
                },
                "program": fake_claude,
            }),
            &mut Ctx::new(None, false, Waker::new(|| {})),
        );

        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module
            .command(
                &Command::new(
                    "agents.resume",
                    vec!["work".into(), explicit_repo.to_string_lossy().into_owned()],
                ),
                &mut cx,
            )
            .unwrap();
        let effects = cx.take_effects();
        let [Effect::Run(cmd)] = effects.as_slice() else {
            panic!("expected resume tab.new command");
        };
        assert_eq!(cmd.name, "tab.new");
        assert_eq!(cmd.args[0], "shell");
        let payload: Value = serde_json::from_str(&cmd.args[1]).unwrap();
        assert_eq!(payload["cwd"], explicit_repo.to_string_lossy().as_ref());
        assert_eq!(
            payload["env"]["CLAUDE_CONFIG_DIR"],
            acct_work.to_string_lossy().as_ref()
        );
        assert_eq!(payload["program"], fake_claude.to_string_lossy().as_ref());
        assert_eq!(payload["args"], json!(["--resume"]));
        assert_eq!(payload["title"], "work · resume");

        module.on_bus(
            &BusEvent {
                name: "layout.changed".into(),
                payload: json!({
                    "tabs": [{
                        "active": true,
                        "panes": [
                            {"slot": 1, "kind": "shell", "focused": false},
                            {"slot": 2, "kind": "shell", "focused": true}
                        ]
                    }]
                }),
            },
            &mut Ctx::new(None, false, Waker::new(|| {})),
        );
        module
            .shared
            .lock()
            .unwrap()
            .panes
            .insert(2, agent_pane(&focused_repo));

        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module
            .command(
                &Command::new("agents.resume", vec!["personal".into()]),
                &mut cx,
            )
            .unwrap();
        let effects = cx.take_effects();
        let [Effect::Run(cmd)] = effects.as_slice() else {
            panic!("expected focused-pane resume tab.new command");
        };
        let payload: Value = serde_json::from_str(&cmd.args[1]).unwrap();
        assert_eq!(payload["cwd"], focused_repo.to_string_lossy().as_ref());
        assert_eq!(
            payload["env"]["CLAUDE_CONFIG_DIR"],
            acct_personal.to_string_lossy().as_ref()
        );
        assert_eq!(payload["args"], json!(["--resume"]));
        assert_eq!(payload["title"], "personal · resume");

        let err = module
            .command(
                &Command::new("agents.resume", vec!["missing".into()]),
                &mut cx,
            )
            .unwrap_err();
        assert!(err.contains("personal") && err.contains("work"));
        assert!(
            module
                .command(
                    &Command::new(
                        "agents.resume",
                        vec![
                            "work".into(),
                            root.join("no-such-dir").to_string_lossy().into_owned(),
                        ],
                    ),
                    &mut cx,
                )
                .is_err()
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn register_declares_launch_resume_commands_and_account_fallback_token() {
        let mut module = AgentsModule::default();
        let mut reg = term_core::Registry::default();
        let name = module.name();
        module.register(&mut reg.for_module(0, name));
        assert!(reg.commands.contains_key("agents.launch"));
        assert!(reg.commands.contains_key("agents.resume"));
        assert!(
            reg.tokens.iter().any(|token| {
                token.name == "agents.account" && token.fallback == Some("ui.muted")
            })
        );
    }

    #[test]
    fn launch_failure_leaves_no_orphan_wt_dir_and_rejects_mismatched_existing_dir() {
        let (repo, _) = git_repo();
        let root = tmp();
        let acct_work = root.join("acct-work");
        fs::create_dir_all(&acct_work).unwrap();
        let wt_base = repo.parent().unwrap().join(format!(
            "{}-wt",
            repo.file_name().unwrap().to_string_lossy()
        ));
        let checked_out_branch = String::from_utf8(git(&repo, &["branch", "--show-current"]))
            .unwrap()
            .trim()
            .to_owned();

        let (wake_tx, wake_rx) = mpsc::channel();
        let waker = Waker::new(move || {
            let _ = wake_tx.send(());
        });
        let mut module = AgentsModule::default();
        module.start(
            &json!({ "accounts": { "work": acct_work } }),
            &mut Ctx::new(None, false, waker),
        );

        let sync_notify = |module: &mut AgentsModule| {
            wake_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut sync = Ctx::new(None, false, Waker::new(|| {}));
            module.on_bus(
                &BusEvent {
                    name: "app.sync".into(),
                    payload: Value::Null,
                },
                &mut sync,
            );
            let effects = sync.take_effects();
            assert_eq!(effects.len(), 1);
            assert!(matches!(effects[0], Effect::Notify { slot: None, .. }));
        };

        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        checked_out_branch,
                    ],
                ),
                &mut cx,
            )
            .unwrap();
        sync_notify(&mut module);
        assert!(!wt_base.exists());

        let plain_target = wt_base.join("plain");
        fs::create_dir_all(&plain_target).unwrap();
        fs::write(plain_target.join("keep.txt"), "keep\n").unwrap();
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        "plain".into(),
                    ],
                ),
                &mut cx,
            )
            .unwrap();
        sync_notify(&mut module);
        assert_eq!(
            fs::read_to_string(plain_target.join("keep.txt")).unwrap(),
            "keep\n"
        );

        let other_repo = wt_base.join("other-repo");
        fs::create_dir_all(&other_repo).unwrap();
        git(&other_repo, &["init", "--quiet", "-b", "other-repo"]);
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        "other-repo".into(),
                    ],
                ),
                &mut cx,
            )
            .unwrap();
        sync_notify(&mut module);
        assert!(other_repo.join(".git").is_dir());

        let wrong_branch_wt = wt_base.join("feat/expected");
        git(
            &repo,
            &[
                "worktree",
                "add",
                wrong_branch_wt.to_str().unwrap(),
                "-b",
                "other-branch",
            ],
        );
        module
            .command(
                &Command::new(
                    "agents.launch",
                    vec![
                        "work".into(),
                        repo.to_string_lossy().into_owned(),
                        "feat/expected".into(),
                    ],
                ),
                &mut cx,
            )
            .unwrap();
        sync_notify(&mut module);
        let actual_branch =
            String::from_utf8(git(&wrong_branch_wt, &["branch", "--show-current"])).unwrap();
        assert_eq!(actual_branch.trim(), "other-branch");

        drop(module);
        let _ = fs::remove_dir_all(&wt_base);
        let _ = fs::remove_dir_all(repo);
        let _ = fs::remove_dir_all(root);
    }
}
