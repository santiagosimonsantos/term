use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use term_config::ZoneConfig;
use term_core::{BusEvent, Color, KeyEvent, ModuleRegistry, MouseButton};

use super::*;

#[derive(Default)]
struct Probe {
    log: Vec<String>,
    damaged: bool,
    draws: usize,
}

type Shared = Rc<RefCell<Probe>>;

struct ProbeModule(Shared);
struct ProbeComp(Shared, &'static str);

impl Module for ProbeModule {
    fn name(&self) -> &'static str {
        "probe"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("probe");
        reg.component("panel");
        reg.component("sidebar");
        reg.command("probe.ping", "test");
        reg.command("probe.chain", "test");
        reg.key("ctrl+p", "probe.ping");
        reg.subscribe("probe.*");
    }

    fn create(
        &mut self,
        kind: &str,
        config: &serde_json::Value,
        _: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        if let Some(w) = config.get("cell_width") {
            self.0
                .borrow_mut()
                .log
                .push(format!("create {kind} {w}x{}", config["cell_height"]));
        }
        let kind = match kind {
            "probe" => "probe",
            "panel" => "panel",
            _ => "sidebar",
        };
        Some(Box::new(ProbeComp(self.0.clone(), kind)))
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        self.0.borrow_mut().log.push(format!("cmd {}", cmd.name));
        match cmd.name.as_str() {
            "probe.chain" => cx.publish("probe.done", serde_json::Value::Null),
            _ => cx.effect(Effect::CopyToClipboard("x".into())),
        }
        Ok(())
    }

    fn on_bus(&mut self, ev: &BusEvent, _: &mut Ctx) {
        self.0.borrow_mut().log.push(format!("bus {}", ev.name));
    }
}

impl Component for ProbeComp {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled {
        let what = match ev {
            Event::Key(_) => "key".to_owned(),
            Event::Text(t) => format!("text {t}"),
            Event::Paste(t) => format!("paste {t}"),
            Event::Mouse(m) => format!("mouse {} {}", m.pos.x, m.pos.y),
            Event::Focus(f) => format!("focus {f}"),
            Event::Bus(b) => format!("bus {}", b.name),
        };
        self.0
            .borrow_mut()
            .log
            .push(format!("{} {what} focused={}", self.1, cx.focused));
        Handled::Yes
    }

    fn draw(&mut self, _: Rect, _: &mut Scene, _: &Theme) {
        let mut p = self.0.borrow_mut();
        p.draws += 1;
        p.damaged = false;
    }

    fn damaged(&self) -> bool {
        self.0.borrow().damaged
    }
}

fn app_with(layout: LayoutConfig, keys: &[(&str, &str)]) -> (App, Shared) {
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout = layout;
    loaded.config.window.padding = 0.0;
    loaded.config.keys = keys
        .iter()
        .map(|(k, c)| (KeyChord::parse(k).unwrap(), Command::parse(c).unwrap()))
        .collect();
    let (values, _) = term_config::load_theme(std::path::Path::new("/nonexistent"), "nocturno");
    loaded.theme_values = values;
    let mut app = App::new(
        vec![Box::new(ProbeModule(shared.clone()))],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    (app, shared)
}

fn with_sidebar() -> LayoutConfig {
    LayoutConfig {
        left: Some(ZoneConfig {
            component: "sidebar".into(),
            width: Some(100.0),
            ..ZoneConfig::default()
        }),
        center: "tabs(probe)".into(),
        ..LayoutConfig::default()
    }
}

fn key(chord: &str) -> Event {
    let c = KeyChord::parse(chord).unwrap();
    Event::Key(KeyEvent {
        key: c.key,
        mods: c.mods,
        pressed: true,
        repeat: false,
    })
}

fn log(shared: &Shared) -> Vec<String> {
    std::mem::take(&mut shared.borrow_mut().log)
}

const SIZE: Size = Size::new(400.0, 300.0);

#[test]
fn config_keys_override_defaults_and_swallow_their_text() {
    let (mut app, s) = app_with(with_sidebar(), &[("ctrl+p", "layout.toggle sidebar")]);
    app.input(key("ctrl+p"));
    app.input(Event::Text("p".into()));
    assert!(!app.layout.zones[0].visible);
    assert!(log(&s).is_empty());
    app.input(key("a"));
    app.input(Event::Text("a".into()));
    assert_eq!(
        log(&s),
        ["probe key focused=true", "probe text a focused=true"]
    );
}

#[test]
fn default_key_runs_module_command_and_effects_reach_outbox() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    app.input(key("ctrl+p"));
    assert_eq!(log(&s), ["cmd probe.ping"]);
    assert_eq!(app.take_outbox(), [Effect::CopyToClipboard("x".into())]);
}

#[test]
fn builtin_commands_validate_arguments() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    assert!(
        app.run(Command::parse("layout.toggle nope").unwrap())
            .is_err()
    );
    assert!(app.run(Command::parse("layout.toggle").unwrap()).is_err());
    assert!(
        app.run(Command::parse("window.opacity x").unwrap())
            .is_err()
    );
    assert!(app.run(Command::parse("theme.set nope").unwrap()).is_err());
    assert!(app.run(Command::parse("nope.cmd").unwrap()).is_err());
    assert!(
        app.run(Command::parse("layout.toggle sidebar").unwrap())
            .is_ok()
    );
    assert!(!app.layout.zones[0].visible);
}

fn background(scene: &Scene) -> Color {
    match &scene.prims[0] {
        Prim::Rect { fill, .. } => *fill,
        p => panic!("{p:?}"),
    }
}

#[test]
fn theme_and_opacity_change_the_background() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    let dark = background(&app.frame(SIZE));
    app.run(Command::parse("window.opacity 2").unwrap())
        .unwrap();
    assert_eq!(background(&app.frame(SIZE)).a, 1.0);
    app.run(Command::parse("window.opacity 0.5").unwrap())
        .unwrap();
    assert_eq!(background(&app.frame(SIZE)).a, 0.5);
    app.run(Command::parse("theme.set papel").unwrap()).unwrap();
    let light = background(&app.frame(SIZE));
    assert_ne!((light.r, light.g, light.b), (dark.r, dark.g, dark.b));
}

#[test]
fn idle_app_needs_no_frame_and_only_damaged_slots_redraw() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    assert!(app.needs_frame());
    app.frame(SIZE);
    assert_eq!(s.borrow().draws, 2);
    assert!(!app.needs_frame());
    app.frame(SIZE);
    assert_eq!(s.borrow().draws, 2);
    app.apply(vec![Effect::Damage(SlotId(1))]);
    assert!(app.needs_frame());
    app.frame(SIZE);
    assert_eq!(s.borrow().draws, 3);
    s.borrow_mut().damaged = true;
    assert!(app.needs_frame());
    app.frame(SIZE);
    assert_eq!(s.borrow().draws, 4);
    app.frame(Size::new(500.0, 300.0));
    assert_eq!(s.borrow().draws, 6);
}

#[test]
fn esc_closes_overlay_and_restores_focus() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    app.run(Command::parse("layout.overlay panel").unwrap())
        .unwrap();
    assert!(app.layout.overlay.is_some());
    app.input(key("a"));
    assert_eq!(
        log(&s),
        [
            "probe focus false focused=false",
            "panel focus true focused=true",
            "panel key focused=true"
        ]
    );
    app.input(key("esc"));
    app.input(Event::Text("\u{1b}".into()));
    assert!(app.layout.overlay.is_none());
    assert_eq!(log(&s), ["probe focus true focused=true"]);
    app.input(key("esc"));
    assert_eq!(log(&s), ["probe key focused=true"]);
}

#[test]
fn mouse_goes_to_slot_under_pointer_in_its_coordinates_and_focuses_on_click() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    app.frame(SIZE);
    let at = |x, kind| {
        Event::Mouse(MouseEvent {
            pos: Point::new(x, 10.0),
            kind,
            mods: Mods::NONE,
        })
    };
    app.input(at(150.0, MouseKind::Move));
    app.input(at(20.0, MouseKind::Down(MouseButton::Left)));
    app.input(at(250.0, MouseKind::Move));
    app.input(at(250.0, MouseKind::Up(MouseButton::Left)));
    assert_eq!(
        log(&s),
        [
            "probe mouse 50 10 focused=true",
            "probe focus false focused=false",
            "sidebar focus true focused=true",
            "sidebar mouse 20 10 focused=true",
            "sidebar mouse 250 10 focused=true",
            "sidebar mouse 250 10 focused=true",
        ]
    );
}

#[test]
fn published_events_reach_subscribed_modules_and_their_components() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    app.run(Command::parse("probe.chain").unwrap()).unwrap();
    let l = log(&s);
    assert_eq!(l[..2], ["cmd probe.chain", "bus probe.done"]);
    assert_eq!(l.len(), 4);
    assert!(
        l[2..]
            .iter()
            .all(|e| e.ends_with("bus probe.done focused=false")
                || e.ends_with("bus probe.done focused=true"))
    );
}

#[test]
fn ipc_requests_are_answered_with_the_command_result() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    let (tx, rx) = mpsc::channel();
    let (rtx, rrx) = mpsc::channel();
    for c in ["layout.toggle sidebar", "layout.toggle nope"] {
        tx.send(Request {
            command: Command::parse(c).unwrap(),
            reply: rtx.clone(),
        })
        .unwrap();
    }
    app.serve(&rx);
    assert_eq!(rrx.try_recv().unwrap(), Ok(()));
    assert!(rrx.try_recv().unwrap().is_err());
    let names: Vec<_> = app.command_specs().iter().map(|s| s.name).collect();
    assert!(names.contains(&"theme.set") && names.contains(&"probe.ping"));
}

#[test]
fn without_modules_the_window_is_just_the_theme_background() {
    let loaded = Loaded {
        theme_values: term_config::load_theme(std::path::Path::new("/nonexistent"), "nocturno").0,
        ..Loaded::default()
    };
    let mut app = App::new(
        Vec::new(),
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    let scene = app.frame(SIZE);
    assert_eq!(scene.prims.len(), 1);
    assert_ne!(background(&scene), Color::TRANSPARENT);
    app.input(key("a"));
    assert!(!app.needs_frame());
}

#[test]
fn bound_key_without_text_does_not_eat_later_text() {
    let (mut app, s) = app_with(with_sidebar(), &[("ctrl+t", "window.opacity 1")]);
    app.input(key("ctrl+t"));
    app.input(key("a"));
    app.input(Event::Text("a".into()));
    assert_eq!(
        log(&s),
        ["probe key focused=true", "probe text a focused=true"]
    );
}

#[test]
fn reload_applies_layout_and_keeps_unchanged_instances() {
    let (mut app, s) = app_with(with_sidebar(), &[]);
    let dir = std::env::temp_dir().join(format!("term-app-relayout-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[layout]\ncenter = \"panel\"\nleft = { component = \"sidebar\", width = 50, visible = false }\n",
    )
    .unwrap();
    app.config_dir = dir.clone();
    let sidebar = app.layout.zones[0].node.clone();
    let center = app.layout.center.clone();
    app.reload_config();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(app.layout.zones[0].node, sidebar);
    assert_eq!(
        (app.layout.zones[0].size, app.layout.zones[0].visible),
        (50.0, false)
    );
    assert_ne!(app.layout.center, center);
    assert_eq!(app.instances.len(), 2);
    app.input(key("a"));
    assert_eq!(log(&s).last().unwrap(), "panel key focused=true");
}

#[test]
fn serve_answers_a_bounded_batch_and_wakes_for_the_rest() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (mut app, _) = app_with(with_sidebar(), &[]);
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    app.waker = Waker::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let (tx, rx) = mpsc::channel();
    let (rtx, rrx) = mpsc::channel();
    for _ in 0..MAX_REQUESTS_PER_WAKE + 8 {
        tx.send(Request {
            command: Command::parse("window.opacity 1").unwrap(),
            reply: rtx.clone(),
        })
        .unwrap();
    }
    app.serve(&rx);
    assert_eq!(rrx.try_iter().count(), MAX_REQUESTS_PER_WAKE);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    app.serve(&rx);
    assert_eq!(rrx.try_iter().count(), 8);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn components_get_the_font_cell_size_in_their_config() {
    let shared = Shared::default();
    let mut app = App::new(
        vec![Box::new(ProbeModule(shared.clone()))],
        Loaded::default(),
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.set_cell(Size::new(9.0, 18.0));
    app.run(Command::parse("layout.overlay panel").unwrap())
        .unwrap();
    assert_eq!(log(&shared)[0], "create panel 9.0x18.0");
}
