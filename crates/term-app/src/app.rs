use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use term_config::{Config, FontConfig, LayoutConfig, Loaded};
use term_core::{
    Axis, BusEvent, Command, CommandSpec, Component, Ctx, Effect, Event, Handled, Header, Key,
    KeyChord, Layout, Mods, Module, MouseEvent, MouseKind, NamedKey, Node, Overlay, OverlayArea,
    Point, Prim, Rect, Registry, Scene, Size, SlotId, Theme, ThemeValue, Waker, Zone, ZoneSide,
};
use term_ipc::Request;

const APP_COMMANDS: [(&str, &str); 15] = [
    (
        "app.notify",
        "show a native notification: app.notify <title> [text...]",
    ),
    ("font.size", "change font size: font.size <n|+n|-n|reset>"),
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
    ("tab.new", "new tab: tab.new [component] [json]"),
    ("tab.close", "close active tab: tab.close"),
    ("tab.next", "select next tab: tab.next"),
    ("tab.prev", "select previous tab: tab.prev"),
    ("tab.select", "select tab by 1-based index: tab.select <n>"),
    ("tab.move", "move active tab: tab.move <left|right>"),
    (
        "pane.split",
        "split focused pane: pane.split <right|down> [component]",
    ),
    ("pane.close", "close focused pane: pane.close"),
    (
        "pane.focus",
        "focus pane: pane.focus <next|prev|left|right|up|down|slot>",
    ),
];
const SIDE_ZONE: f32 = 240.0;
const EDGE_ZONE: f32 = 24.0;
const MAX_CHAINED_COMMANDS: usize = 64;
const MAX_REQUESTS_PER_WAKE: usize = 32;
const HEADER_SIZE: f32 = 28.0;
const COMPONENT_SYNC: &str = "app.sync";
const MIN_FONT_SIZE: f32 = 6.0;
const MAX_FONT_SIZE: f32 = 72.0;
type PaneBounds = (f32, f32, f32, f32);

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
    tab_focus: Vec<Option<SlotId>>,
    focus_before_overlay: Option<SlotId>,
    grab: Option<SlotId>,
    config_dir: PathBuf,
    loaded: Loaded,
    theme: Theme,
    opacity: f32,
    keys: Vec<(KeyChord, Command)>,
    runtime_keys: Vec<(KeyChord, Command)>,
    waker: Waker,
    component_wakes: Arc<Mutex<HashSet<SlotId>>>,
    module_wakes: Arc<Mutex<HashSet<usize>>>,
    size: Size,
    top_inset: f32,
    cell: Option<Size>,
    font_size: f32,
    dirty_all: bool,
    damaged: HashSet<SlotId>,
    titles: HashMap<SlotId, String>,
    layout_changed: bool,
    exit_requested: bool,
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
        let font_size = loaded.config.font.size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        let mut app = App {
            modules,
            registry,
            instances: HashMap::new(),
            next_slot: 0,
            layout: Layout::new(empty()),
            focus: None,
            tab_focus: Vec::new(),
            focus_before_overlay: None,
            grab: None,
            config_dir,
            theme: Theme::default(),
            opacity: 1.0,
            keys: Vec::new(),
            runtime_keys: Vec::new(),
            loaded,
            waker,
            component_wakes: Arc::new(Mutex::new(HashSet::new())),
            module_wakes: Arc::new(Mutex::new(HashSet::new())),
            size: Size::new(0.0, 0.0),
            top_inset: 0.0,
            cell: None,
            font_size,
            dirty_all: true,
            damaged: HashSet::new(),
            titles: HashMap::new(),
            layout_changed: false,
            exit_requested: false,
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
        let focus = self.tab_focus.first().copied().flatten();
        self.focus = None;
        self.set_focus(focus);
        self.dirty_all = true;
        self.layout_changed = true;
        let queue = self.start_modules();
        self.drain(queue);
    }

    fn start_modules(&mut self) -> VecDeque<Effect> {
        let mut queue = VecDeque::new();
        for m in 0..self.modules.len() {
            let config = self.loaded.config.module(self.modules[m].name()).clone();
            let mut cx = Ctx::new(None, false, self.module_waker(m));
            self.modules[m].start(&config, &mut cx);
            queue.extend(cx.take_effects());
        }
        queue
    }

    pub fn should_exit(&self) -> bool {
        self.exit_requested
    }

    /// Font cell size handed to new components as `cell_width`/`cell_height` in their config.
    pub fn set_cell(&mut self, cell: Size) {
        self.cell = Some(cell);
    }

    pub fn config(&self) -> &Config {
        &self.loaded.config
    }

    pub fn font(&self) -> FontConfig {
        FontConfig {
            size: self.font_size,
            ..self.loaded.config.font.clone()
        }
    }

    pub fn command_specs(&self) -> Vec<CommandSpec> {
        let mut specs: Vec<_> = self
            .registry
            .commands
            .values()
            .map(|(_, s)| s.clone())
            .chain(self.registry.prefixes.keys().map(|&name| CommandSpec {
                name,
                help: "commands registered under this prefix",
            }))
            .collect();
        specs.sort_by_key(|s| s.name);
        specs
    }

    pub fn reload_config(&mut self) {
        let old = self.loaded.config.layout.clone();
        let old_font = self.loaded.config.font.clone();
        self.loaded = self.loaded.reload(&self.config_dir);
        self.runtime_keys.clear();
        self.apply_config();
        if self.loaded.config.layout != old {
            self.relayout();
        }
        self.refresh_tab_header();
        let mut queue = self.start_modules();
        if self.loaded.config.font != old_font {
            if (self.loaded.config.font.size - old_font.size).abs() > f32::EPSILON {
                self.font_size = self
                    .loaded
                    .config
                    .font
                    .size
                    .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
            }
            if let Some(ev) = self.update_font_cell() {
                queue.push_back(Effect::Publish(ev));
            }
        }
        self.drain(queue);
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
            self.remove_instance(s);
            if self.focus == Some(s) {
                self.focus = None;
                self.set_focus(first_slot(&self.layout.center));
            }
        }
        self.mark_layout_changed();
    }

    fn apply_config(&mut self) {
        for e in &self.loaded.errors {
            log(e);
        }
        let c = &self.loaded.config;
        self.opacity = c.window.opacity.clamp(0.0, 1.0);
        self.rebuild_keys();
        self.set_theme(self.loaded.theme_values.clone());
    }

    fn rebuild_keys(&mut self) {
        self.keys = self
            .loaded
            .config
            .keys
            .iter()
            .cloned()
            .chain(self.runtime_keys.iter().cloned())
            .chain(
                term_platform::default_keys()
                    .iter()
                    .filter_map(|(key, command)| {
                        Some((KeyChord::parse(key)?, Command::parse(command)?))
                    }),
            )
            .chain(self.registry.keys.iter().cloned())
            .collect();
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
        let kind = center_component(&cfg.center);
        let pane = self.reuse(kind, pool).map_or_else(empty, Node::Slot);
        self.tab_focus = vec![first_slot(&pane)];
        let header = if self.tab_header_visible(1) {
            self.registry
                .component_owner("tabs")
                .and_then(|_| self.reuse("tabs", pool))
                .map(|slot| Header {
                    slot,
                    size: HEADER_SIZE,
                })
        } else {
            None
        };
        let center = Node::Stack {
            active: 0,
            children: vec![pane],
            header,
        };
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
        self.create_with_config(kind, None)
    }

    fn create_with_config(
        &mut self,
        kind: &str,
        overrides: Option<&serde_json::Map<String, Value>>,
    ) -> Option<SlotId> {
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
        if let Some(overrides) = overrides {
            as_object(&mut config)?.extend(overrides.clone());
        }
        if let (Some(cell), Some(obj)) = (self.cell, as_object(&mut config)) {
            obj.insert("cell_width".into(), cell.w.into());
            obj.insert("cell_height".into(), cell.h.into());
        }
        let mut cx = Ctx::new(Some(slot), false, self.component_waker(slot));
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
            return self.builtin(cmd, queue);
        }
        let mut cx = Ctx::new(None, false, self.waker.clone());
        let r = self.modules[owner].command(cmd, &mut cx);
        queue.extend(cx.take_effects());
        r
    }

    fn builtin(&mut self, cmd: &Command, queue: &mut VecDeque<Effect>) -> Result<(), String> {
        if cmd.name.starts_with("tab.") {
            return self.tab_command(cmd);
        }
        if cmd.name.starts_with("pane.") {
            return self.pane_command(cmd);
        }
        let arg = cmd
            .args
            .first()
            .map(String::as_str)
            .ok_or_else(|| format!("{} needs an argument", cmd.name))?;
        match cmd.name.as_str() {
            "app.notify" => {
                self.outbox.push(Effect::Notify {
                    title: arg.to_owned(),
                    body: cmd.args[1..].join(" "),
                    slot: self.focus,
                });
                return Ok(());
            }
            "font.size" => {
                if cmd.args.len() != 1 {
                    return Err("usage: font.size <n|+n|-n|reset>".into());
                }
                return self.apply_font_size(arg, queue);
            }
            "layout.toggle" => {
                self.layout
                    .toggle(arg)
                    .ok_or_else(|| format!("no zone {arg:?}"))?;
                self.layout_changed = true;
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
                self.layout_changed = true;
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

    fn apply_font_size(&mut self, arg: &str, queue: &mut VecDeque<Effect>) -> Result<(), String> {
        let target = if arg == "reset" {
            self.loaded
                .config
                .font
                .size
                .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            let value: f32 = arg
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite())
                .ok_or_else(|| format!("bad font size {arg:?}"))?;
            let next = if arg.starts_with(['+', '-']) {
                self.font_size + value
            } else {
                value
            };
            if !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&next) {
                return Err(format!("font size out of range (6..=72): {next}"));
            }
            next
        };
        if (target - self.font_size).abs() <= f32::EPSILON {
            return Ok(());
        }
        self.font_size = target;
        if let Some(ev) = self.update_font_cell() {
            queue.push_back(Effect::Publish(ev));
        }
        self.dirty_all = true;
        Ok(())
    }

    fn update_font_cell(&mut self) -> Option<BusEvent> {
        let font = self.font();
        let cell = term_render::cell_size(&term_render::Fonts::new(
            font.family,
            font.size,
            font.line_height,
        ));
        if self.cell == Some(cell) {
            return None;
        }
        self.cell = Some(cell);
        self.dirty_all = true;
        Some(BusEvent {
            name: "font.changed".into(),
            payload: json!({
                "cell_width": cell.w,
                "cell_height": cell.h,
            }),
        })
    }

    fn tab_command(&mut self, cmd: &Command) -> Result<(), String> {
        match cmd.name.as_str() {
            "tab.new" => {
                if cmd.args.len() > 2 {
                    return Err("usage: tab.new [component] [json]".into());
                }
                let overrides = cmd
                    .args
                    .get(1)
                    .map(|json| {
                        let value: Value = serde_json::from_str(json)
                            .map_err(|error| format!("invalid tab.new JSON: {error}"))?;
                        value
                            .as_object()
                            .cloned()
                            .ok_or_else(|| "tab.new JSON must be an object".to_owned())
                    })
                    .transpose()?;
                let kind = cmd.args.first().cloned().unwrap_or_else(|| {
                    center_component(&self.loaded.config.layout.center).to_owned()
                });
                let slot = self
                    .create_with_config(&kind, overrides.as_ref())
                    .ok_or_else(|| format!("cannot create tab component {kind:?}"))?;
                let Node::Stack {
                    active, children, ..
                } = &mut self.layout.center
                else {
                    return Err("central layout is not a tab stack".into());
                };
                children.push(Node::Slot(slot));
                self.tab_focus.push(Some(slot));
                *active = children.len() - 1;
                self.refresh_tab_header();
                self.exit_requested = false;
                self.set_focus(Some(slot));
                self.mark_layout_changed();
                Ok(())
            }
            "tab.close" => {
                require_arg_count(cmd, 0, 0)?;
                let active = self.active_tab().ok_or("no active tab")?;
                self.close_tab(active);
                Ok(())
            }
            "tab.next" | "tab.prev" => {
                require_arg_count(cmd, 0, 0)?;
                let len = self.tab_count();
                if len > 1 {
                    let active = self.active_tab().unwrap_or(0);
                    let next = if cmd.name == "tab.next" {
                        (active + 1) % len
                    } else {
                        (active + len - 1) % len
                    };
                    self.select_tab(next)?;
                }
                Ok(())
            }
            "tab.select" => {
                require_arg_count(cmd, 1, 1)?;
                let n = parse_index(&cmd.args[0])?;
                self.select_tab(n.checked_sub(1).ok_or("tab index starts at 1")?)
            }
            "tab.move" => {
                require_arg_count(cmd, 1, 1)?;
                let active = self.active_tab().ok_or("no active tab")?;
                let target = match cmd.args[0].as_str() {
                    "left" => active.checked_sub(1),
                    "right" => (active + 1 < self.tab_count()).then_some(active + 1),
                    _ => return Err("usage: tab.move <left|right>".into()),
                };
                if let Some(target) = target {
                    if let Node::Stack {
                        active: selected,
                        children,
                        ..
                    } = &mut self.layout.center
                    {
                        children.swap(active, target);
                        *selected = target;
                    }
                    self.tab_focus.swap(active, target);
                    self.set_focus(self.tab_focus[target]);
                    self.mark_layout_changed();
                }
                Ok(())
            }
            _ => Err(format!("unknown command {}", cmd.name)),
        }
    }

    fn pane_command(&mut self, cmd: &Command) -> Result<(), String> {
        match cmd.name.as_str() {
            "pane.split" => {
                require_arg_count(cmd, 1, 2)?;
                let axis = match cmd.args[0].as_str() {
                    "right" => Axis::Horizontal,
                    "down" => Axis::Vertical,
                    _ => return Err("usage: pane.split <right|down> [component]".into()),
                };
                let focused = self.focus.ok_or("no focused pane")?;
                let kind = cmd
                    .args
                    .get(1)
                    .cloned()
                    .or_else(|| {
                        self.instances
                            .get(&focused)
                            .map(|instance| instance.kind.clone())
                    })
                    .ok_or("focused pane has no component")?;
                let slot = self
                    .create(&kind)
                    .ok_or_else(|| format!("cannot create pane component {kind:?}"))?;
                let active = self.active_tab().ok_or("no active tab")?;
                let Some(tab) = self.tab_node_mut(active) else {
                    self.instances.remove(&slot);
                    return Err("no active tab".into());
                };
                if !replace_slot(tab, focused, axis, slot) {
                    self.instances.remove(&slot);
                    return Err("focused pane is not in the active tab".into());
                }
                self.tab_focus[active] = Some(slot);
                self.set_focus(Some(slot));
                self.mark_layout_changed();
                Ok(())
            }
            "pane.close" => {
                require_arg_count(cmd, 0, 0)?;
                let focused = self.focus.ok_or("no focused pane")?;
                self.close_pane(focused);
                Ok(())
            }
            "pane.focus" => {
                require_arg_count(cmd, 1, 1)?;
                let active = self.active_tab().ok_or("no active tab")?;
                let Some(node) = self.tab_node(active) else {
                    return Err("no active tab".into());
                };
                let panes = pane_slots(node);
                let Some(focused) = self.focus else {
                    return Err("no focused pane".into());
                };
                let target = match cmd.args[0].as_str() {
                    "next" => adjacent_slot(&panes, focused, 1),
                    "prev" => adjacent_slot(&panes, focused, -1),
                    "left" | "right" | "up" | "down" => {
                        directional_slot(node, focused, cmd.args[0].as_str())
                    }
                    value => {
                        let id = SlotId(parse_index(value)? as u64);
                        let tab = (0..self.tab_count())
                            .find(|t| {
                                self.tab_node(*t)
                                    .is_some_and(|n| pane_slots(n).contains(&id))
                            })
                            .ok_or_else(|| format!("no pane {value}"))?;
                        self.select_tab(tab)?;
                        if let Some(f) = self.tab_focus.get_mut(tab) {
                            *f = Some(id);
                        }
                        Some(id)
                    }
                }
                .ok_or_else(|| format!("no pane in direction {:?}", cmd.args[0]))?;
                self.set_focus(Some(target));
                Ok(())
            }
            _ => Err(format!("unknown command {}", cmd.name)),
        }
    }

    fn tab_count(&self) -> usize {
        match &self.layout.center {
            Node::Stack { children, .. } => children.len(),
            _ => 0,
        }
    }

    fn hide_single_tab(&self) -> bool {
        self.registry
            .component_owner("tabs")
            .filter(|module| *module < self.modules.len())
            .is_some_and(|module| {
                self.loaded
                    .config
                    .module(self.modules[module].name())
                    .get("hide_single")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    }

    fn tab_header_visible(&self, count: usize) -> bool {
        count > 0
            && self.registry.component_owner("tabs").is_some()
            && !(count == 1 && self.hide_single_tab())
    }

    fn refresh_tab_header(&mut self) {
        let visible = self.tab_header_visible(self.tab_count());
        let current = match &self.layout.center {
            Node::Stack { header, .. } => header.map(|header| header.slot),
            _ => None,
        };
        match (visible, current) {
            (true, None) => {
                if let Some(slot) = self.create("tabs")
                    && let Node::Stack { header, .. } = &mut self.layout.center
                {
                    *header = Some(Header {
                        slot,
                        size: HEADER_SIZE,
                    });
                }
            }
            (false, Some(slot)) => {
                if let Node::Stack { header, .. } = &mut self.layout.center {
                    *header = None;
                }
                self.remove_instance(slot);
            }
            _ => {}
        }
    }

    fn active_tab(&self) -> Option<usize> {
        match &self.layout.center {
            Node::Stack {
                active, children, ..
            } if *active < children.len() => Some(*active),
            _ => None,
        }
    }

    fn tab_node(&self, index: usize) -> Option<&Node> {
        match &self.layout.center {
            Node::Stack { children, .. } => children.get(index),
            _ => None,
        }
    }

    fn tab_node_mut(&mut self, index: usize) -> Option<&mut Node> {
        match &mut self.layout.center {
            Node::Stack { children, .. } => children.get_mut(index),
            _ => None,
        }
    }

    fn select_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tab_count() {
            return Err(format!("no tab {}", index + 1));
        }
        if self.active_tab() == Some(index) {
            return Ok(());
        }
        if let Node::Stack { active, .. } = &mut self.layout.center {
            *active = index;
        }
        self.set_focus(self.tab_focus.get(index).copied().flatten());
        self.mark_layout_changed();
        Ok(())
    }

    fn close_tab(&mut self, index: usize) {
        self.close_tab_inner(index, false);
    }

    fn close_tab_inner(&mut self, index: usize, preserve_focus: bool) {
        let node = if let Node::Stack {
            active, children, ..
        } = &mut self.layout.center
        {
            if index >= children.len() {
                return;
            }
            let node = children.remove(index);
            if children.is_empty() {
                *active = 0;
            } else if *active > index {
                *active -= 1;
            } else if *active == index {
                *active = index.min(children.len() - 1);
            }
            node
        } else {
            return;
        };
        self.tab_focus.remove(index);
        self.remove_instances(&node);
        self.refresh_tab_header();
        if self.tab_count() == 0 {
            self.exit_requested = true;
            self.set_focus(None);
            self.waker.wake();
        } else if !preserve_focus {
            let active = self.active_tab().unwrap_or(0);
            self.set_focus(self.tab_focus.get(active).copied().flatten());
        }
        self.mark_layout_changed();
    }

    fn close_pane(&mut self, slot: SlotId) {
        let Some(active) = self.active_tab() else {
            return;
        };
        self.close_pane_in_tab(active, slot, self.focus != Some(slot));
    }

    fn close_pane_in_tab(&mut self, index: usize, slot: SlotId, preserve_focus: bool) {
        let was_focused = self.focus == Some(slot);
        let removed = self
            .tab_node_mut(index)
            .is_some_and(|node| remove_slot(node, slot));
        if !removed {
            return;
        }
        self.remove_instance(slot);
        if self
            .tab_node(index)
            .is_some_and(|node| pane_slots(node).is_empty())
        {
            self.close_tab_inner(index, preserve_focus);
            return;
        }
        let replacement = self
            .tab_focus
            .get(index)
            .copied()
            .flatten()
            .filter(|focus| {
                *focus != slot
                    && self
                        .tab_node(index)
                        .is_some_and(|node| contains_slot(node, *focus))
            })
            .or_else(|| self.tab_node(index).and_then(first_slot));
        self.tab_focus[index] = replacement;
        if was_focused {
            self.set_focus(replacement);
        }
        self.mark_layout_changed();
    }

    fn remove_instance(&mut self, slot: SlotId) {
        self.instances.remove(&slot);
        self.titles.remove(&slot);
        self.damaged.remove(&slot);
        if self.grab == Some(slot) {
            self.grab = None;
        }
        if self.focus_before_overlay == Some(slot) {
            self.focus_before_overlay = self.fallback_pane();
        }
    }

    fn remove_instances(&mut self, node: &Node) {
        for slot in pane_slots(node) {
            self.remove_instance(slot);
        }
    }

    fn fallback_pane(&self) -> Option<SlotId> {
        let Node::Stack {
            active, children, ..
        } = &self.layout.center
        else {
            return first_slot(&self.layout.center);
        };
        children
            .get(*active)
            .and_then(first_slot)
            .or_else(|| children.iter().find_map(first_slot))
    }

    fn mark_layout_changed(&mut self) {
        self.layout_changed = true;
        self.dirty_all = true;
    }

    fn close_overlay(&mut self) -> bool {
        let Some(o) = self.layout.close_overlay() else {
            return false;
        };
        let mut gone = Vec::new();
        slots(&o.node, &mut gone);
        for s in &gone {
            self.remove_instance(*s);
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
        loop {
            let Some(e) = queue.pop_front() else {
                if self.layout_changed {
                    self.layout_changed = false;
                    queue.push_back(Effect::Publish(self.layout_event()));
                    continue;
                }
                break;
            };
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
                    self.handle_app_event(&ev);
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
                Effect::BindKey(chord, cmd) => {
                    self.runtime_keys.retain(|(c, _)| *c != chord);
                    self.runtime_keys.push((chord, cmd));
                    self.rebuild_keys();
                }
                other => self.outbox.push(other),
            }
        }
    }

    fn handle_app_event(&mut self, ev: &BusEvent) {
        match ev.name.as_str() {
            "pane.title" => {
                let Some(slot) = ev.payload.get("slot").and_then(Value::as_u64).map(SlotId) else {
                    return;
                };
                let Some(title) = ev.payload.get("title").and_then(Value::as_str) else {
                    return;
                };
                if self.instances.contains_key(&slot)
                    && self.titles.get(&slot).map(String::as_str) != Some(title)
                {
                    self.titles.insert(slot, title.to_owned());
                    self.mark_layout_changed();
                }
            }
            "pane.exited" => {
                if let Some(slot) = ev.payload.get("slot").and_then(Value::as_u64).map(SlotId) {
                    self.close_pane_anywhere(slot);
                }
            }
            _ => {}
        }
    }

    fn close_pane_anywhere(&mut self, slot: SlotId) {
        let index = match &self.layout.center {
            Node::Stack { children, .. } => {
                children.iter().position(|node| contains_slot(node, slot))
            }
            _ => None,
        };
        if let Some(index) = index {
            let preserve_focus = self.active_tab() != Some(index) || self.focus != Some(slot);
            self.close_pane_in_tab(index, slot, preserve_focus);
        }
    }

    fn layout_event(&self) -> BusEvent {
        let (active, children) = match &self.layout.center {
            Node::Stack {
                active, children, ..
            } => (*active, children.as_slice()),
            node => (0, std::slice::from_ref(node)),
        };
        let tabs = children
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let panes: Vec<_> = pane_slots(node)
                    .into_iter()
                    .map(|slot| {
                        let kind = self
                            .instances
                            .get(&slot)
                            .map(|instance| instance.kind.as_str())
                            .unwrap_or("");
                        json!({
                            "slot": slot.0,
                            "kind": kind,
                            "title": self.titles.get(&slot).map(String::as_str).unwrap_or(""),
                            "focused": self.focus == Some(slot),
                        })
                    })
                    .collect();
                let title = self
                    .tab_focus
                    .get(index)
                    .copied()
                    .flatten()
                    .and_then(|slot| self.titles.get(&slot))
                    .map(String::as_str)
                    .unwrap_or("");
                json!({"active": index == active, "title": title, "panes": panes})
            })
            .collect::<Vec<_>>();
        let zones: Vec<_> = self
            .layout
            .zones
            .iter()
            .map(|zone| json!({"name": zone.name, "visible": zone.visible}))
            .collect();
        BusEvent {
            name: "layout.changed".into(),
            payload: json!({"tabs": tabs, "zones": zones}),
        }
    }

    pub fn sync_woken_components(&mut self) {
        let modules: BTreeSet<usize> = self
            .module_wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .collect();
        let sync = BusEvent {
            name: COMPONENT_SYNC.into(),
            payload: Value::Null,
        };
        let mut queue = VecDeque::new();
        for m in modules {
            if self.registry.subscribers(COMPONENT_SYNC).any(|s| s == m) {
                let mut cx = Ctx::new(None, false, self.module_waker(m));
                self.modules[m].on_bus(&sync, &mut cx);
                queue.extend(cx.take_effects());
            }
        }
        if !queue.is_empty() {
            self.drain(queue);
        }
        let slots: Vec<_> = {
            let mut wakes = self
                .component_wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            wakes.drain().collect()
        };
        let event = Event::Bus(BusEvent {
            name: COMPONENT_SYNC.into(),
            payload: Value::Null,
        });
        for slot in slots {
            let subscribed = self.instances.get(&slot).is_some_and(|instance| {
                self.registry
                    .subscribers(COMPONENT_SYNC)
                    .any(|m| m == instance.module)
            });
            if subscribed {
                self.send(slot, &event);
            }
        }
    }

    fn module_waker(&self, m: usize) -> Waker {
        let wakes = self.module_wakes.clone();
        let app_waker = self.waker.clone();
        Waker::new(move || {
            wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(m);
            app_waker.wake();
        })
    }

    fn component_waker(&self, slot: SlotId) -> Waker {
        let wakes = self.component_wakes.clone();
        let app_waker = self.waker.clone();
        Waker::new(move || {
            wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(slot);
            app_waker.wake();
        })
    }

    fn call(&mut self, slot: SlotId, ev: &Event) -> (Handled, Vec<Effect>) {
        let focused = self.focus == Some(slot);
        let waker = self.component_waker(slot);
        let Some(inst) = self.instances.get_mut(&slot) else {
            return (Handled::No, Vec::new());
        };
        let mut cx = Ctx::new(Some(slot), focused, waker);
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
        if let Some(active) = self.active_tab()
            && self
                .tab_node(active)
                .is_some_and(|node| slot.is_some_and(|s| contains_slot(node, s)))
        {
            self.tab_focus[active] = slot;
        }
        if let Some(old) = std::mem::replace(&mut self.focus, slot) {
            self.send(old, &Event::Focus(false));
        }
        if let Some(new) = slot {
            self.send(new, &Event::Focus(true));
        }
        self.mark_layout_changed();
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
        content_area(self.size, self.loaded.config.window.padding, self.top_inset)
    }

    pub fn set_top_inset(&mut self, top: f32) {
        if (top - self.top_inset).abs() > f32::EPSILON {
            self.top_inset = top;
            self.dirty_all = true;
        }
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

fn content_area(size: Size, padding: f32, top_inset: f32) -> Rect {
    let area = Rect::new(0.0, top_inset, size.w, (size.h - top_inset).max(0.0));
    area.inset(padding)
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
    match node {
        Node::Slot(slot) => Some(*slot),
        Node::Split { children, .. } => children.iter().find_map(|(_, child)| first_slot(child)),
        Node::Stack {
            active, children, ..
        } => children.get(*active).and_then(first_slot),
    }
}

fn center_component(center: &str) -> &str {
    let center = center.trim();
    center
        .strip_prefix("tabs(")
        .and_then(|kind| kind.strip_suffix(')'))
        .unwrap_or(center)
}

fn require_arg_count(cmd: &Command, min: usize, max: usize) -> Result<(), String> {
    if (min..=max).contains(&cmd.args.len()) {
        Ok(())
    } else {
        Err(format!("invalid arguments for {}", cmd.name))
    }
}

fn parse_index(value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .ok()
        .filter(|index| *index > 0)
        .ok_or_else(|| format!("invalid positive index {value:?}"))
}

fn pane_slots(node: &Node) -> Vec<SlotId> {
    let mut out = Vec::new();
    match node {
        Node::Slot(slot) => out.push(*slot),
        Node::Split { children, .. } => {
            for (_, child) in children {
                out.extend(pane_slots(child));
            }
        }
        Node::Stack { children, .. } => {
            for child in children {
                out.extend(pane_slots(child));
            }
        }
    }
    out
}

fn contains_slot(node: &Node, slot: SlotId) -> bool {
    pane_slots(node).contains(&slot)
}

fn replace_slot(node: &mut Node, target: SlotId, axis: Axis, slot: SlotId) -> bool {
    if matches!(node, Node::Slot(current) if *current == target) {
        *node = Node::Split {
            axis,
            children: vec![(1.0, Node::Slot(target)), (1.0, Node::Slot(slot))],
        };
        return true;
    }
    match node {
        Node::Split { children, .. } => children
            .iter_mut()
            .any(|(_, child)| replace_slot(child, target, axis, slot)),
        Node::Stack { children, .. } => children
            .iter_mut()
            .any(|child| replace_slot(child, target, axis, slot)),
        Node::Slot(_) => false,
    }
}

fn remove_slot(node: &mut Node, target: SlotId) -> bool {
    if matches!(node, Node::Slot(current) if *current == target) {
        *node = empty();
        return true;
    }
    let removed = match node {
        Node::Split { children, .. } => {
            let removed = children
                .iter_mut()
                .any(|(_, child)| remove_slot(child, target));
            if removed {
                children.retain(|(_, child)| !is_empty(child));
            }
            removed
        }
        Node::Stack { children, .. } => {
            let removed = children.iter_mut().any(|child| remove_slot(child, target));
            if removed {
                children.retain(|child| !is_empty(child));
            }
            removed
        }
        Node::Slot(_) => false,
    };
    if removed {
        match node {
            Node::Split { children, .. } if children.len() == 1 => {
                let (_, child) = children.remove(0);
                *node = child;
            }
            Node::Split { children, .. } if children.is_empty() => *node = empty(),
            Node::Stack { children, .. } if children.len() == 1 => *node = children.remove(0),
            Node::Stack { children, .. } if children.is_empty() => *node = empty(),
            _ => {}
        }
    }
    removed
}

fn is_empty(node: &Node) -> bool {
    match node {
        Node::Split { children, .. } => children.is_empty(),
        Node::Stack { children, .. } => children.is_empty(),
        Node::Slot(_) => false,
    }
}

fn adjacent_slot(slots: &[SlotId], current: SlotId, delta: isize) -> Option<SlotId> {
    if slots.len() < 2 {
        return None;
    }
    let index = slots.iter().position(|slot| *slot == current)? as isize;
    Some(slots[(index + delta).rem_euclid(slots.len() as isize) as usize])
}

fn directional_slot(node: &Node, current: SlotId, direction: &str) -> Option<SlotId> {
    let mut bounds: Vec<(SlotId, PaneBounds)> = Vec::new();
    pane_bounds(node, (0.0, 0.0, 1.0, 1.0), &mut bounds);
    let (_, current_bounds) = *bounds.iter().find(|(slot, _)| *slot == current)?;
    bounds
        .into_iter()
        .filter_map(|(slot, candidate)| {
            if slot == current {
                return None;
            }
            let (gap, overlap) = match direction {
                "left" if candidate.0 + candidate.2 <= current_bounds.0 => (
                    current_bounds.0 - (candidate.0 + candidate.2),
                    interval_overlap(
                        candidate.1,
                        candidate.1 + candidate.3,
                        current_bounds.1,
                        current_bounds.1 + current_bounds.3,
                    ),
                ),
                "right" if candidate.0 >= current_bounds.0 + current_bounds.2 => (
                    candidate.0 - (current_bounds.0 + current_bounds.2),
                    interval_overlap(
                        candidate.1,
                        candidate.1 + candidate.3,
                        current_bounds.1,
                        current_bounds.1 + current_bounds.3,
                    ),
                ),
                "up" if candidate.1 + candidate.3 <= current_bounds.1 => (
                    current_bounds.1 - (candidate.1 + candidate.3),
                    interval_overlap(
                        candidate.0,
                        candidate.0 + candidate.2,
                        current_bounds.0,
                        current_bounds.0 + current_bounds.2,
                    ),
                ),
                "down" if candidate.1 >= current_bounds.1 + current_bounds.3 => (
                    candidate.1 - (current_bounds.1 + current_bounds.3),
                    interval_overlap(
                        candidate.0,
                        candidate.0 + candidate.2,
                        current_bounds.0,
                        current_bounds.0 + current_bounds.2,
                    ),
                ),
                _ => return None,
            };
            (overlap > 0.0).then_some((slot, gap, -overlap))
        })
        .min_by(|(_, ag, ao), (_, bg, bo)| ag.total_cmp(bg).then(ao.total_cmp(bo)))
        .map(|(slot, _, _)| slot)
}

fn interval_overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

fn pane_bounds(node: &Node, area: PaneBounds, out: &mut Vec<(SlotId, PaneBounds)>) {
    let (x, y, w, h) = area;
    match node {
        Node::Slot(slot) => out.push((*slot, area)),
        Node::Split { axis, children } => {
            let total: f32 = children.iter().map(|(weight, _)| weight.max(0.0)).sum();
            if total <= 0.0 {
                return;
            }
            let mut offset = 0.0;
            for (weight, child) in children {
                let portion = weight.max(0.0) / total;
                let child_area = match axis {
                    Axis::Horizontal => (x + w * offset, y, w * portion, h),
                    Axis::Vertical => (x, y + h * offset, w, h * portion),
                };
                pane_bounds(child, child_area, out);
                offset += portion;
            }
        }
        Node::Stack {
            active, children, ..
        } => {
            if let Some(child) = children.get(*active) {
                pane_bounds(child, area, out);
            }
        }
    }
}

pub fn log(msg: &str) {
    eprintln!("term: {msg}");
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
