use std::collections::HashMap;
use std::sync::Arc;

use crate::command::{Command, CommandSpec};
use crate::event::{BusEvent, Event, Handled, KeyChord};
use crate::geom::Rect;
use crate::layout::SlotId;
use crate::scene::Scene;
use crate::theme::{Theme, TokenDecl};

/// A compile-time feature of `term-app`. Modules never know each other: they register
/// what they offer and talk through commands and bus events.
pub trait Module {
    fn name(&self) -> &'static str;

    fn register(&mut self, reg: &mut ModuleRegistry<'_>);

    /// Builds an instance of a component kind this module registered.
    /// `config` is the module's `[modules.<name>]` table (or `Null`).
    fn create(
        &mut self,
        kind: &str,
        config: &serde_json::Value,
        cx: &mut Ctx,
    ) -> Option<Box<dyn Component>>;

    /// Runs a command this module registered. `Err` is shown to the user / returned to `termctl`.
    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String>;

    /// Bus events whose name this module subscribed to.
    fn on_bus(&mut self, _ev: &BusEvent, _cx: &mut Ctx) {}

    /// At startup and after each config reload, with `[modules.<name>]` (or `Null`).
    /// Waking `cx.waker()` later sends this module an `app.sync` bus event if it subscribed to it.
    fn start(&mut self, _config: &serde_json::Value, _cx: &mut Ctx) {}
}

/// One instance in one slot. `draw` never touches disk or network:
/// data is gathered elsewhere and only marks damage.
pub trait Component {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled;

    /// `area` is in window coordinates; draw only inside it.
    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme);

    /// True if the last `draw` is stale. The app repaints only damaged slots.
    fn damaged(&self) -> bool;
}

/// Wakes the main loop from any thread (PTY reader, module data thread).
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Waker {
        Waker(Arc::new(f))
    }

    pub fn wake(&self) {
        (self.0)()
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

/// What a module or component asks the app to do; applied after the call returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Run(Command),
    Publish(BusEvent),
    CopyToClipboard(String),
    /// Answered with `Event::Paste` to the focused component.
    RequestPaste,
    Damage(SlotId),
    /// Native notification; clicking it focuses `slot` if given.
    Notify {
        title: String,
        body: String,
        slot: Option<SlotId>,
    },
    /// Runtime binding; `[keys]` in config wins. Cleared on config reload.
    BindKey(KeyChord, Command),
}

/// Context of one call: who is being called and where its effects go.
#[derive(Debug)]
pub struct Ctx {
    /// Slot of the component being called; `None` for module-level calls.
    pub slot: Option<SlotId>,
    pub focused: bool,
    waker: Waker,
    effects: Vec<Effect>,
}

impl Ctx {
    pub fn new(slot: Option<SlotId>, focused: bool, waker: Waker) -> Ctx {
        Ctx {
            slot,
            focused,
            waker,
            effects: Vec::new(),
        }
    }

    pub fn run(&mut self, cmd: Command) {
        self.effects.push(Effect::Run(cmd));
    }

    pub fn publish(&mut self, name: impl Into<String>, payload: serde_json::Value) {
        self.effects.push(Effect::Publish(BusEvent {
            name: name.into(),
            payload,
        }));
    }

    pub fn effect(&mut self, e: Effect) {
        self.effects.push(e);
    }

    /// For threads the module spawns.
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
}

/// Everything the modules declared, indexed by owner. Built once at startup by `term-app`.
#[derive(Debug, Default)]
pub struct Registry {
    pub components: HashMap<&'static str, usize>,
    pub commands: HashMap<&'static str, (usize, CommandSpec)>,
    /// Commands without an exact owner that start with a prefix go to its module.
    pub prefixes: HashMap<&'static str, usize>,
    /// Default bindings; `[keys]` in config overrides them.
    pub keys: Vec<(KeyChord, Command)>,
    pub tokens: Vec<TokenDecl>,
    pub subscriptions: Vec<(&'static str, usize)>,
    pub conflicts: Vec<String>,
}

/// A module's view of the registry while it registers.
pub struct ModuleRegistry<'a> {
    reg: &'a mut Registry,
    module: usize,
    name: &'static str,
}

impl Registry {
    /// `module` is the index of the module in `term-app`'s list.
    pub fn for_module(&mut self, module: usize, name: &'static str) -> ModuleRegistry<'_> {
        ModuleRegistry {
            reg: self,
            module,
            name,
        }
    }

    pub fn command_owner(&self, name: &str) -> Option<usize> {
        self.commands.get(name).map(|(m, _)| *m).or_else(|| {
            self.prefixes
                .iter()
                .filter(|(p, _)| name.starts_with(**p))
                .max_by_key(|(p, _)| p.len())
                .map(|(_, m)| *m)
        })
    }

    pub fn component_owner(&self, kind: &str) -> Option<usize> {
        self.components.get(kind).copied()
    }

    pub fn subscribers<'a>(&'a self, event: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.subscriptions
            .iter()
            .filter(move |(n, _)| {
                *n == event
                    || *n == "*"
                    || n.strip_suffix(".*")
                        .is_some_and(|p| event.strip_prefix(p).is_some_and(|r| r.starts_with('.')))
            })
            .map(|(_, m)| *m)
    }
}

impl ModuleRegistry<'_> {
    pub fn component(&mut self, kind: &'static str) {
        if self.reg.components.insert(kind, self.module).is_some() {
            self.conflict(format!("component {kind}"));
        }
    }

    pub fn command(&mut self, name: &'static str, help: &'static str) {
        let spec = CommandSpec { name, help };
        if self
            .reg
            .commands
            .insert(name, (self.module, spec))
            .is_some()
        {
            self.conflict(format!("command {name}"));
        }
    }

    pub fn command_prefix(&mut self, prefix: &'static str) {
        if self.reg.prefixes.insert(prefix, self.module).is_some() {
            self.conflict(format!("command prefix {prefix}"));
        }
    }

    /// Panics on a malformed literal: default bindings are code, not user input.
    pub fn key(&mut self, chord: &str, command: &str) {
        let k = KeyChord::parse(chord).unwrap_or_else(|| panic!("bad chord {chord:?}"));
        let c = Command::parse(command).unwrap_or_else(|| panic!("bad command {command:?}"));
        self.reg.keys.push((k, c));
    }

    pub fn token(&mut self, name: &'static str, fallback: Option<&'static str>) {
        self.reg.tokens.push(TokenDecl { name, fallback });
    }

    /// Exact name, `prefix.*` for a whole namespace, or `*` for every event.
    pub fn subscribe(&mut self, event: &'static str) {
        self.reg.subscriptions.push((event, self.module));
    }

    fn conflict(&mut self, what: String) {
        self.reg
            .conflicts
            .push(format!("{what} registered twice (last: {})", self.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_by_owner_and_reports_conflicts() {
        let mut r = Registry::default();
        {
            let mut m = r.for_module(0, "shell");
            m.component("shell");
            m.command("shell.new", "open a shell");
            m.key("ctrl+t", "shell.new");
            m.subscribe("pane.*");
        }
        r.for_module(1, "other").command("shell.new", "dup");
        assert_eq!(r.component_owner("shell"), Some(0));
        assert_eq!(r.command_owner("shell.new"), Some(1));
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.keys[0].1.name, "shell.new");
    }

    #[test]
    fn subscriptions_match_exact_and_namespace() {
        let mut r = Registry::default();
        r.for_module(0, "a").subscribe("pane.*");
        r.for_module(1, "b").subscribe("agents.state");
        assert_eq!(r.subscribers("pane.opened").collect::<Vec<_>>(), [0]);
        assert_eq!(r.subscribers("agents.state").collect::<Vec<_>>(), [1]);
        assert_eq!(r.subscribers("panel.x").count(), 0);
        assert_eq!(r.subscribers("pane").count(), 0);
    }

    #[test]
    fn exact_command_owner_beats_prefix_and_prefixes_conflict() {
        let mut r = Registry::default();
        r.for_module(0, "script").command_prefix("lua.");
        r.for_module(1, "other").command("lua.fixed", "exact");
        assert_eq!(r.command_owner("lua.hola"), Some(0));
        assert_eq!(r.command_owner("lua.fixed"), Some(1));
        assert_eq!(r.command_owner("luax.hola"), None);
        assert!(r.conflicts.is_empty());
        r.for_module(1, "other").command_prefix("lua.");
        assert_eq!(r.conflicts.len(), 1);
    }

    #[test]
    fn star_subscription_gets_every_event() {
        let mut r = Registry::default();
        r.for_module(0, "script").subscribe("*");
        assert_eq!(r.subscribers("pane.opened").collect::<Vec<_>>(), [0]);
        assert_eq!(r.subscribers("app.sync").collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn ctx_collects_effects_in_order() {
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        cx.run(Command::parse("layout.toggle sidebar").unwrap());
        cx.publish("pane.opened", serde_json::Value::Null);
        let e = cx.take_effects();
        assert!(matches!(e[0], Effect::Run(_)));
        assert!(matches!(e[1], Effect::Publish(_)));
        assert!(cx.take_effects().is_empty());
    }
}
