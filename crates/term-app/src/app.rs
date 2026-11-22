use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use term_config::{Config, LayoutConfig, Loaded};
use term_core::{
    Axis, Command, CommandSpec, Component, Ctx, Effect, Event, Handled, Key, KeyChord, Layout,
    Mods, Module, MouseEvent, MouseKind, NamedKey, Node, Overlay, OverlayArea, Point, Prim, Rect,
    Registry, Scene, Size, SlotId, Theme, ThemeValue, Waker, Zone, ZoneSide,
};
use term_ipc::Request;

const APP_COMMANDS: [(&str, &str); 4] = [
    ("layout.toggle", "show or hide a zone: layout.toggle <zone>"),
    (
        "layout.overlay",
        "open a component full screen, esc closes it: layout.overlay <component>",
    ),
    ("theme.set", "switch theme: theme.set <name>"),
    (
        "window.opacity",
        "background opacity: window.opacity <0..1>",
    ),
];
const SIDE_ZONE: f32 = 240.0;
const EDGE_ZONE: f32 = 24.0;
const MAX_CHAINED_COMMANDS: usize = 64;
const MAX_REQUESTS_PER_WAKE: usize = 32;

struct Instance {
    module: usize,
    kind: String,
    comp: Box<dyn Component>,
    scene: Scene,
    area: Option<Rect>,
}

pub struct App {
    modules: Vec<Box<dyn Module>>,
    registry: Registry,
    instances: HashMap<SlotId, Instance>,
    next_slot: u64,
    pub layout: Layout,
    focus: Option<SlotId>,
    focus_before_overlay: Option<SlotId>,
    grab: Option<SlotId>,
    config_dir: PathBuf,
    loaded: Loaded,
    theme: Theme,
    opacity: f32,
    keys: Vec<(KeyChord, Command)>,
    waker: Waker,
    size: Size,
    cell: Option<Size>,
    dirty_all: bool,
    damaged: HashSet<SlotId>,
    swallow_text: bool,
    outbox: Vec<Effect>,
    pub drawn: u64,
}

impl App {
    pub fn new(
        mut modules: Vec<Box<dyn Module>>,
        loaded: Loaded,
        config_dir: PathBuf,
        waker: Waker,
    ) -> App {
        let mut registry = Registry::default();
        for (i, m) in modules.iter_mut().enumerate() {
            let name = m.name();
            m.register(&mut registry.for_module(i, name));
        }
        let mut reg = registry.for_module(modules.len(), "app");
        for (name, help) in APP_COMMANDS {
            reg.command(name, help);
        }
        for c in &registry.conflicts {
            log(c);
        }
        let mut app = App {
            modules,
            registry,
            instances: HashMap::new(),
            next_slot: 0,
            layout: Layout::new(empty()),
            focus: None,
            focus_before_overlay: None,
            grab: None,
            config_dir,
            theme: Theme::default(),
            opacity: 1.0,
            keys: Vec::new(),
            loaded,
            waker,
            size: Size::new(0.0, 0.0),
            cell: None,
            dirty_all: true,
            damaged: HashSet::new(),
            swallow_text: false,
            outbox: Vec::new(),
            drawn: 0,
        };
        app.apply_config();
        app
    }

    /// Creates the components of the configured layout; call once the environment for child processes is set.
    pub fn start(&mut self) {
        self.layout = self.build_layout(&self.loaded.config.layout.clone(), &mut Vec::new());
        self.focus = first_slot(&self.layout.center);
        self.dirty_all = true;
    }

    /// Font cell size handed to new components as `cell_width`/`cell_height` in their config.
    pub fn set_cell(&mut self, cell: Size) {
        self.cell = Some(cell);
    }

    pub fn config(&self) -> &Config {
        &self.loaded.config
    }

    pub fn command_specs(&self) -> Vec<CommandSpec> {
        let mut specs: Vec<_> = self
            .registry
            .commands
            .values()
            .map(|(_, s)| s.clone())
            .collect();
        specs.sort_by_key(|s| s.name);
        specs
    }

    pub fn reload_config(&mut self) {
        let old = self.loaded.config.layout.clone();
        self.loaded = self.loaded.reload(&self.config_dir);
        self.apply_config();
        if self.loaded.config.layout != old {
            self.relayout();
        }
    }

    /// Rebuilds the base layout from config, keeping instances whose component kind is unchanged.
    fn relayout(&mut self) {
        let mut pool = Vec::new();
        slots(&self.layout.center, &mut pool);
        for z in &self.layout.zones {
            slots(&z.node, &mut pool);
        }
        let cfg = self.loaded.config.layout.clone();
        let overlay = self.layout.overlay.take();
        self.layout = self.build_layout(&cfg, &mut pool);
        self.layout.overlay = overlay;
        for s in pool {
            self.instances.remove(&s);
            if self.grab == Some(s) {
                self.grab = None;
            }
            if self.focus_before_overlay == Some(s) {
                self.focus_before_overlay = first_slot(&self.layout.center);
            }
            if self.focus == Some(s) {
                self.focus = None;
                self.set_focus(first_slot(&self.layout.center));
            }
        }
        self.dirty_all = true;
    }

    fn apply_config(&mut self) {
        for e in &self.loaded.errors {
            log(e);
        }
        let c = &self.loaded.config;
        self.opacity = c.window.opacity.clamp(0.0, 1.0);
        self.keys = c.keys.iter().chain(&self.registry.keys).cloned().collect();
        self.set_theme(self.loaded.theme_values.clone());
    }

    fn set_theme(&mut self, values: HashMap<String, ThemeValue>) {
        self.theme = Theme::new(values, &self.registry.tokens);
        let missing = self.theme.missing(&self.registry.tokens);
        if !missing.is_empty() {
            log(&format!("theme lacks tokens: {}", missing.join(", ")));
        }
        self.dirty_all = true;
    }

    fn build_layout(&mut self, cfg: &LayoutConfig, pool: &mut Vec<SlotId>) -> Layout {
        let kind = cfg.center.trim();
        let kind = kind
            .strip_prefix("tabs(")
            .and_then(|k| k.strip_suffix(')'))
            .unwrap_or(kind);
        let center = self.reuse(kind, pool).map_or_else(empty, Node::Slot);
        let mut layout = Layout::new(center);
        let zones = [
            (ZoneSide::Left, &cfg.left, SIDE_ZONE),
            (ZoneSide::Right, &cfg.right, SIDE_ZONE),
            (ZoneSide::Top, &cfg.top, EDGE_ZONE),
            (ZoneSide::Bottom, &cfg.bottom, EDGE_ZONE),
        ];
        for (side, z, size) in zones {
            let Some(z) = z else { continue };
            if let Some(slot) = self.reuse(&z.component, pool) {
                layout.zones.push(Zone {
                    name: z.component.clone(),
                    side,
                    size: z.extent().unwrap_or(size),
                    visible: z.visible,
                    node: Node::Slot(slot),
                });
            }
        }
        layout
    }

    fn reuse(&mut self, kind: &str, pool: &mut Vec<SlotId>) -> Option<SlotId> {
        let found = pool
            .iter()
            .position(|s| self.instances.get(s).is_some_and(|i| i.kind == kind));
        match found {
            Some(i) => Some(pool.swap_remove(i)),
            None => self.create(kind),
        }
    }

    fn create(&mut self, kind: &str) -> Option<SlotId> {
        let Some(module) = self
            .registry
            .component_owner(kind)
            .filter(|m| *m < self.modules.len())
        else {
            log(&format!("no module provides component {kind:?}"));
            return None;
        };
        self.next_slot += 1;
        let slot = SlotId(self.next_slot);
        let mut config = self
            .loaded
            .config
            .module(self.modules[module].name())
            .clone();
        if let (Some(cell), Some(obj)) = (self.cell, as_object(&mut config)) {
            obj.insert("cell_width".into(), cell.w.into());
            obj.insert("cell_height".into(), cell.h.into());
        }
        let mut cx = Ctx::new(Some(slot), false, self.waker.clone());
        let comp = self.modules[module].create(kind, &config, &mut cx)?;
        self.instances.insert(
            slot,
            Instance {
                module,
                kind: kind.to_owned(),
                comp,
                scene: Scene::default(),
                area: None,
            },
        );
        self.apply(cx.take_effects());
        Some(slot)
    }

    pub fn run(&mut self, cmd: Command) -> Result<(), String> {
        let mut queue = VecDeque::new();
        let r = self.dispatch(&cmd, &mut queue);
        self.drain(queue);
        r
    }

    pub fn serve(&mut self, requests: &Receiver<Request>) {
        for _ in 0..MAX_REQUESTS_PER_WAKE {
            let Ok(req) = requests.try_recv() else {
                return;
            };
            let r = self.run(req.command);
            let _ = req.reply.send(r);
        }
        self.waker.wake();
    }

    fn dispatch(&mut self, cmd: &Command, queue: &mut VecDeque<Effect>) -> Result<(), String> {
        let owner = self
            .registry
            .command_owner(&cmd.name)
            .ok_or_else(|| format!("unknown command {}", cmd.name))?;
        if owner == self.modules.len() {
            return self.builtin(cmd);
        }
        let mut cx = Ctx::new(None, false, self.waker.clone());
        let r = self.modules[owner].command(cmd, &mut cx);
        queue.extend(cx.take_effects());
        r
    }

    fn builtin(&mut self, cmd: &Command) -> Result<(), String> {
        let arg = cmd
            .args
            .first()
            .map(String::as_str)
            .ok_or_else(|| format!("{} needs an argument", cmd.name))?;
        match cmd.name.as_str() {
            "layout.toggle" => {
                self.layout
                    .toggle(arg)
                    .ok_or_else(|| format!("no zone {arg:?}"))?;
            }
            "layout.overlay" => {
                let slot = self
                    .create(arg)
                    .ok_or_else(|| format!("cannot open {arg:?}"))?;
                self.close_overlay();
                self.layout.open_overlay(Overlay {
                    name: arg.to_owned(),
                    area: OverlayArea::Full,
                    node: Node::Slot(slot),
                });
                self.focus_before_overlay = self.focus;
                self.set_focus(Some(slot));
            }
            "theme.set" => {
                let (values, errors) = term_config::load_theme(&self.config_dir, arg);
                if !errors.is_empty() {
                    return Err(errors.join("; "));
                }
                self.set_theme(values);
            }
            "window.opacity" => {
                let v: f32 = arg
                    .parse()
                    .ok()
                    .filter(|v: &f32| v.is_finite())
                    .ok_or_else(|| format!("bad opacity {arg:?}"))?;
                self.opacity = v.clamp(0.0, 1.0);
            }
            _ => return Err(format!("unknown command {}", cmd.name)),
        }
        self.dirty_all = true;
        Ok(())
    }

    fn close_overlay(&mut self) -> bool {
        let Some(o) = self.layout.close_overlay() else {
            return false;
        };
        let mut gone = Vec::new();
        slots(&o.node, &mut gone);
        for s in &gone {
            self.instances.remove(s);
        }
        if self.grab.is_some_and(|g| gone.contains(&g)) {
            self.grab = None;
        }
        let back = self.focus_before_overlay.take();
        self.set_focus(back);
        self.dirty_all = true;
        true
    }

    fn apply(&mut self, effects: Vec<Effect>) {
        self.drain(effects.into());
    }

    fn drain(&mut self, mut queue: VecDeque<Effect>) {
        let mut budget = MAX_CHAINED_COMMANDS;
        while let Some(e) = queue.pop_front() {
            match e {
                Effect::Run(cmd) => {
                    if budget == 0 {
                        log(&format!("command chain too long, dropped {}", cmd.name));
                        continue;
                    }
                    budget -= 1;
                    if let Err(err) = self.dispatch(&cmd, &mut queue) {
                        log(&format!("{}: {err}", cmd.name));
                    }
                }
                Effect::Publish(ev) => {
                    let n = self.modules.len();
                    let subs: BTreeSet<usize> = self
                        .registry
                        .subscribers(&ev.name)
                        .filter(|m| *m < n)
                        .collect();
                    for m in subs {
                        let mut cx = Ctx::new(None, false, self.waker.clone());
                        self.modules[m].on_bus(&ev, &mut cx);
                        queue.extend(cx.take_effects());
                        let targets: Vec<SlotId> = self
                            .instances
                            .iter()
                            .filter(|(_, i)| i.module == m)
                            .map(|(s, _)| *s)
                            .collect();
                        for s in targets {
                            queue.extend(self.call(s, &Event::Bus(ev.clone())).1);
                        }
                    }
                }
                Effect::Damage(s) => {
                    self.damaged.insert(s);
                }
                other => self.outbox.push(other),
            }
        }
    }

    fn call(&mut self, slot: SlotId, ev: &Event) -> (Handled, Vec<Effect>) {
        let focused = self.focus == Some(slot);
        let Some(inst) = self.instances.get_mut(&slot) else {
            return (Handled::No, Vec::new());
        };
        let mut cx = Ctx::new(Some(slot), focused, self.waker.clone());
        let h = inst.comp.on_event(ev, &mut cx);
        (h, cx.take_effects())
    }

    fn send(&mut self, slot: SlotId, ev: &Event) {
        let (_, effects) = self.call(slot, ev);
        self.apply(effects);
    }

    fn set_focus(&mut self, slot: Option<SlotId>) {
        if self.focus == slot {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.focus, slot) {
            self.send(old, &Event::Focus(false));
        }
        if let Some(new) = slot {
            self.send(new, &Event::Focus(true));
        }
    }

    /// Only the `Text` right after a bound key is dropped; any other event disarms that.
    pub fn input(&mut self, ev: Event) {
        let swallow = std::mem::take(&mut self.swallow_text);
        match ev {
            Event::Text(_) if swallow => {}
            Event::Key(k) => {
                if k.pressed
                    && k.mods == Mods::NONE
                    && k.key == Key::Named(NamedKey::Escape)
                    && self.close_overlay()
                {
                    self.swallow_text = true;
                    return;
                }
                let bound = self
                    .keys
                    .iter()
                    .find(|(c, _)| c.matches(&k))
                    .map(|(_, c)| c.clone());
                if let Some(cmd) = bound {
                    self.swallow_text = true;
                    if let Err(e) = self.run(cmd) {
                        log(&e);
                    }
                    return;
                }
                self.send_focus(&Event::Key(k));
            }
            Event::Mouse(m) => self.mouse(m),
            other => self.send_focus(&other),
        }
    }

    pub fn paste(&mut self, text: String) {
        self.send_focus(&Event::Paste(text));
    }

    fn send_focus(&mut self, ev: &Event) {
        if let Some(f) = self.focus {
            self.send(f, ev);
        }
    }

    fn mouse(&mut self, m: MouseEvent) {
        let window = self.content();
        let target = match self.grab {
            Some(g) => self
                .layout
                .compute(window)
                .into_iter()
                .find(|(s, _)| *s == g),
            None => self.layout.hit(window, m.pos),
        };
        let Some((slot, area)) = target else {
            return;
        };
        match m.kind {
            MouseKind::Down(_) => {
                self.grab = Some(slot);
                self.set_focus(Some(slot));
            }
            MouseKind::Up(_) => self.grab = None,
            _ => {}
        }
        let pos = Point::new(m.pos.x - area.x, m.pos.y - area.y);
        self.send(slot, &Event::Mouse(MouseEvent { pos, ..m }));
    }

    pub fn take_outbox(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.outbox)
    }

    pub fn needs_frame(&self) -> bool {
        self.dirty_all
            || !self.damaged.is_empty()
            || self.instances.values().any(|i| i.comp.damaged())
    }

    fn content(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size.w, self.size.h).inset(self.loaded.config.window.padding)
    }

    /// Redraws only damaged or moved components; the rest reuse their last scene.
    pub fn frame(&mut self, size: Size) -> Scene {
        if size != self.size {
            self.size = size;
            self.dirty_all = true;
        }
        let mut bg = self.theme.color("terminal.background");
        bg.a *= self.opacity;
        let mut out = Scene::default();
        out.prims.push(Prim::Rect {
            rect: Rect::new(0.0, 0.0, size.w, size.h),
            fill: bg,
            radius: 0.0,
            border: None,
        });
        for (slot, area) in self.layout.compute(self.content()) {
            let Some(inst) = self.instances.get_mut(&slot) else {
                continue;
            };
            if self.dirty_all
                || inst.area != Some(area)
                || inst.comp.damaged()
                || self.damaged.contains(&slot)
            {
                inst.scene.prims.clear();
                inst.comp.draw(area, &mut inst.scene, &self.theme);
                inst.area = Some(area);
                self.drawn += 1;
            }
            out.prims.extend(inst.scene.prims.iter().cloned());
        }
        self.dirty_all = false;
        self.damaged.clear();
        out
    }
}

fn as_object(v: &mut serde_json::Value) -> Option<&mut serde_json::Map<String, serde_json::Value>> {
    if v.is_null() {
        *v = serde_json::Value::Object(serde_json::Map::new());
    }
    v.as_object_mut()
}

fn empty() -> Node {
    Node::Split {
        axis: Axis::Horizontal,
        children: Vec::new(),
    }
}

fn slots(node: &Node, out: &mut Vec<SlotId>) {
    match node {
        Node::Slot(s) => out.push(*s),
        Node::Split { children, .. } => children.iter().for_each(|(_, c)| slots(c, out)),
        Node::Stack {
            children, header, ..
        } => {
            out.extend(header.map(|h| h.slot));
            children.iter().for_each(|c| slots(c, out));
        }
    }
}

fn first_slot(node: &Node) -> Option<SlotId> {
    let mut v = Vec::new();
    slots(node, &mut v);
    v.first().copied()
}

pub fn log(msg: &str) {
    eprintln!("term: {msg}");
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
