use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::mpsc;

use term_config::ZoneConfig;
use term_core::{BusEvent, Color, KeyEvent, ModuleRegistry, MouseButton};

use super::*;

#[derive(Default)]
struct Probe {
    log: Vec<String>,
    layout_events: Vec<BusEvent>,
    damaged: bool,
    draws: usize,
}

type Shared = Rc<RefCell<Probe>>;

struct ProbeModule {
    shared: Shared,
    subscribe_layout: bool,
    tabs_component: bool,
}
struct ProbeComp(Shared, &'static str);

impl Module for ProbeModule {
    fn name(&self) -> &'static str {
        if self.tabs_component { "tabs" } else { "probe" }
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("probe");
        reg.component("panel");
        reg.component("sidebar");
        if self.tabs_component {
            reg.component("tabs");
        }
        reg.command("probe.ping", "test");
        reg.command("probe.chain", "test");
        reg.key("ctrl+p", "probe.ping");
        reg.subscribe("probe.*");
        if self.subscribe_layout {
            reg.subscribe("layout.changed");
        }
    }

    fn create(
        &mut self,
        kind: &str,
        config: &serde_json::Value,
        _: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        if let Some(w) = config.get("cell_width") {
            self.shared
                .borrow_mut()
                .log
                .push(format!("create {kind} {w}x{}", config["cell_height"]));
        }
        let kind = match kind {
            "probe" => "probe",
            "panel" => "panel",
            "tabs" => "tabs",
            _ => "sidebar",
        };
        Some(Box::new(ProbeComp(self.shared.clone(), kind)))
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        self.shared
            .borrow_mut()
            .log
            .push(format!("cmd {}", cmd.name));
        match cmd.name.as_str() {
            "probe.chain" => cx.publish("probe.done", serde_json::Value::Null),
            _ => cx.effect(Effect::CopyToClipboard("x".into())),
        }
        Ok(())
    }

    fn on_bus(&mut self, ev: &BusEvent, _: &mut Ctx) {
        let mut shared = self.shared.borrow_mut();
        shared.log.push(format!("bus {}", ev.name));
        if ev.name == "layout.changed" {
            shared.layout_events.push(ev.clone());
        }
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
        vec![Box::new(ProbeModule {
            shared: shared.clone(),
            subscribe_layout: false,
            tabs_component: false,
        })],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    shared.borrow_mut().log.clear();
    (app, shared)
}

fn app_with_layout_listener(layout: LayoutConfig) -> (App, Shared) {
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout = layout;
    loaded.config.window.padding = 0.0;
    let mut app = App::new(
        vec![Box::new(ProbeModule {
            shared: shared.clone(),
            subscribe_layout: true,
            tabs_component: true,
        })],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    shared.borrow_mut().log.clear();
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
fn app_notify_queues_a_notification_for_the_focused_pane() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    assert!(app.run(Command::parse("app.notify").unwrap()).is_err());
    app.run(Command::parse("app.notify hello big world").unwrap())
        .unwrap();
    let out = app.take_outbox();
    assert_eq!(out.len(), 1);
    let Effect::Notify { title, body, slot } = &out[0] else {
        panic!("expected a notification");
    };
    assert_eq!((title.as_str(), body.as_str()), ("hello", "big world"));
    assert!(slot.is_some());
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

#[test]
fn tab_commands_create_select_move_and_close_tabs() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    app.run(Command::parse("tab.new").unwrap()).unwrap();
    assert_eq!(app.tab_count(), 2);
    assert_eq!(app.active_tab(), Some(1));
    let second = app.focus.unwrap();

    app.run(Command::parse("tab.select 1").unwrap()).unwrap();
    assert_eq!(app.active_tab(), Some(0));
    let first = app.focus.unwrap();
    app.run(Command::parse("tab.move right").unwrap()).unwrap();
    assert_eq!(app.active_tab(), Some(1));
    assert_eq!(app.focus, Some(first));
    app.run(Command::parse("tab.next").unwrap()).unwrap();
    assert_eq!(app.focus, Some(second));
    app.run(Command::parse("tab.prev").unwrap()).unwrap();
    assert_eq!(app.focus, Some(first));

    app.run(Command::parse("tab.close").unwrap()).unwrap();
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.focus, Some(second));
    app.run(Command::parse("tab.close").unwrap()).unwrap();
    assert_eq!(app.tab_count(), 0);
    assert!(app.should_exit());
}

#[test]
fn hide_single_tabs_header_tracks_tab_count() {
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout = with_sidebar();
    loaded.config.window.padding = 0.0;
    loaded
        .config
        .modules
        .insert("tabs".into(), serde_json::json!({"hide_single": true}));
    let (values, _) = term_config::load_theme(std::path::Path::new("/nonexistent"), "nocturno");
    loaded.theme_values = values;
    let mut app = App::new(
        vec![Box::new(ProbeModule {
            shared,
            subscribe_layout: false,
            tabs_component: true,
        })],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    assert!(matches!(
        &app.layout.center,
        Node::Stack { header: None, .. }
    ));
    assert!(
        !app.instances
            .values()
            .any(|instance| instance.kind == "tabs")
    );

    app.run(Command::parse("tab.new").unwrap()).unwrap();
    assert!(matches!(
        &app.layout.center,
        Node::Stack {
            header: Some(_),
            ..
        }
    ));
    assert!(
        app.instances
            .values()
            .any(|instance| instance.kind == "tabs")
    );

    app.run(Command::parse("tab.close").unwrap()).unwrap();
    assert!(matches!(
        &app.layout.center,
        Node::Stack { header: None, .. }
    ));
    assert!(
        !app.instances
            .values()
            .any(|instance| instance.kind == "tabs")
    );
}

#[test]
fn reload_updates_single_tab_header_for_module_config_changes() {
    let shared = Shared::default();
    let config_dir =
        std::env::temp_dir().join(format!("term-app-tabs-reload-{}", std::process::id()));
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        "[layout]\ncenter = \"tabs(probe)\"\n[layout.left]\ncomponent = \"sidebar\"\nwidth = 100.0\nvisible = true\n[modules.tabs]\nhide_single = false\n",
    )
    .unwrap();
    let mut loaded = Loaded::default();
    loaded.config.layout = with_sidebar();
    loaded.config.window.padding = 0.0;
    loaded
        .config
        .modules
        .insert("tabs".into(), serde_json::json!({"hide_single": false}));
    let (values, _) = term_config::load_theme(std::path::Path::new("/nonexistent"), "nocturno");
    loaded.theme_values = values;
    let mut app = App::new(
        vec![Box::new(ProbeModule {
            shared,
            subscribe_layout: false,
            tabs_component: true,
        })],
        loaded,
        config_dir.clone(),
        Waker::new(|| {}),
    );
    app.start();
    assert!(matches!(
        &app.layout.center,
        Node::Stack {
            header: Some(_),
            ..
        }
    ));

    fs::write(
        config_dir.join("config.toml"),
        "[layout]\ncenter = \"tabs(probe)\"\n[layout.left]\ncomponent = \"sidebar\"\nwidth = 100.0\nvisible = true\n[modules.tabs]\nhide_single = true\n",
    )
    .unwrap();
    app.reload_config();
    assert!(matches!(
        &app.layout.center,
        Node::Stack { header: None, .. }
    ));

    fs::write(
        config_dir.join("config.toml"),
        "[layout]\ncenter = \"tabs(probe)\"\n[layout.left]\ncomponent = \"sidebar\"\nwidth = 100.0\nvisible = true\n[modules.tabs]\nhide_single = false\n",
    )
    .unwrap();
    app.reload_config();
    assert!(matches!(
        &app.layout.center,
        Node::Stack {
            header: Some(_),
            ..
        }
    ));
    drop(app);
    fs::remove_dir_all(config_dir).unwrap();
}

#[test]
fn pane_split_focus_and_close_update_the_active_tab() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    let first = app.focus.unwrap();
    app.run(Command::parse("pane.split right").unwrap())
        .unwrap();
    let second = app.focus.unwrap();
    assert_ne!(first, second);
    app.run(Command::parse("pane.focus left").unwrap()).unwrap();
    assert_eq!(app.focus, Some(first));
    app.run(Command::parse("pane.focus right").unwrap())
        .unwrap();
    assert_eq!(app.focus, Some(second));
    app.run(Command::parse("pane.split down").unwrap()).unwrap();
    let third = app.focus.unwrap();
    app.run(Command::parse("pane.focus up").unwrap()).unwrap();
    assert_eq!(app.focus, Some(second));
    app.run(Command::parse("pane.focus down").unwrap()).unwrap();
    assert_eq!(app.focus, Some(third));
    assert_eq!(pane_slots(app.tab_node(0).unwrap()).len(), 3);

    app.run(Command::parse("pane.close").unwrap()).unwrap();
    assert_eq!(pane_slots(app.tab_node(0).unwrap()).len(), 2);
    assert_eq!(app.tab_count(), 1);
    app.run(Command::parse("pane.close").unwrap()).unwrap();
    assert_eq!(app.tab_count(), 1);
    app.run(Command::parse("pane.close").unwrap()).unwrap();
    assert_eq!(app.tab_count(), 0);
    assert!(app.should_exit());
}

#[test]
fn closing_a_grabbed_pane_does_not_swallow_later_mouse_events() {
    let (mut app, shared) = app_with(with_sidebar(), &[]);
    app.frame(SIZE);
    app.run(Command::parse("pane.split right").unwrap())
        .unwrap();
    let grabbed = app.focus.unwrap();
    let mouse = |x, kind| {
        Event::Mouse(MouseEvent {
            pos: Point::new(x, 10.0),
            kind,
            mods: Mods::NONE,
        })
    };
    app.input(mouse(350.0, MouseKind::Down(MouseButton::Left)));
    assert_eq!(app.grab, Some(grabbed));
    app.run(Command::parse("pane.close").unwrap()).unwrap();
    assert_eq!(app.grab, None);
    app.input(mouse(150.0, MouseKind::Up(MouseButton::Left)));
    app.input(mouse(150.0, MouseKind::Move));
    let log = log(&shared);
    assert_eq!(log.iter().filter(|line| line.contains("mouse")).count(), 3);
    assert!(log.iter().any(|line| line.starts_with("probe mouse 50 10")));
}

#[test]
fn directional_focus_requires_perpendicular_overlap() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    let first = app.focus.unwrap();
    app.run(Command::parse("pane.split right").unwrap())
        .unwrap();
    app.run(Command::parse("pane.split down").unwrap()).unwrap();
    app.set_focus(Some(first));
    assert!(app.run(Command::parse("pane.focus down").unwrap()).is_err());
    assert_eq!(app.focus, Some(first));
}

#[test]
fn closing_an_inactive_tab_preserves_sidebar_and_overlay_focus() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    app.run(Command::parse("tab.new").unwrap()).unwrap();
    let inactive = app.focus.unwrap();
    app.run(Command::parse("tab.select 1").unwrap()).unwrap();
    let sidebar = match &app.layout.zones[0].node {
        Node::Slot(slot) => *slot,
        _ => panic!("sidebar is not a slot"),
    };
    app.set_focus(Some(sidebar));
    app.close_pane_anywhere(inactive);
    assert_eq!(app.focus, Some(sidebar));

    app.run(Command::parse("tab.new").unwrap()).unwrap();
    let saved = app.focus.unwrap();
    app.run(Command::parse("layout.overlay panel").unwrap())
        .unwrap();
    let overlay_focus = app.focus;
    app.close_pane_anywhere(saved);
    assert_eq!(app.focus, overlay_focus);
    assert_eq!(app.focus_before_overlay, Some(SlotId(1)));
    app.input(key("esc"));
    assert_eq!(app.focus, Some(SlotId(1)));
}

#[test]
fn default_tab_shortcut_works_and_layout_events_describe_changes() {
    let (mut app, shared) = app_with_layout_listener(with_sidebar());
    let Node::Stack {
        header: Some(header),
        ..
    } = &app.layout.center
    else {
        panic!("tabs component was not attached as the Stack header");
    };
    assert_eq!(app.instances.get(&header.slot).unwrap().kind, "tabs");
    let initial = shared.borrow().layout_events[0].clone();
    assert_eq!(initial.name, "layout.changed");
    assert_eq!(initial.payload["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(initial.payload["tabs"][0]["active"], true);
    assert_eq!(initial.payload["tabs"][0]["panes"][0]["kind"], "probe");
    assert_eq!(initial.payload["tabs"][0]["panes"][0]["focused"], true);
    assert_eq!(initial.payload["zones"][0]["name"], "sidebar");

    let count = shared.borrow().layout_events.len();
    app.run(Command::parse("tab.select 1").unwrap()).unwrap();
    assert_eq!(shared.borrow().layout_events.len(), count);

    let shortcut = term_platform::default_keys()
        .iter()
        .find_map(|(key, command)| (*command == "tab.new").then_some(*key))
        .unwrap();
    app.input(key(shortcut));
    assert_eq!(app.tab_count(), 2);
    let changed = shared.borrow().layout_events.last().unwrap().clone();
    assert_eq!(changed.payload["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(changed.payload["tabs"][1]["active"], true);

    let slot = app.focus.unwrap().0;
    let title_event = Effect::Publish(BusEvent {
        name: "pane.title".into(),
        payload: serde_json::json!({ "slot": slot, "title": "editor" }),
    });
    app.apply(vec![title_event.clone()]);
    let event_count = shared.borrow().layout_events.len();
    assert_eq!(
        shared.borrow().layout_events.last().unwrap().payload["tabs"][1]["title"],
        "editor"
    );
    app.apply(vec![title_event]);
    assert_eq!(shared.borrow().layout_events.len(), event_count);

    app.run(Command::parse("layout.toggle sidebar").unwrap())
        .unwrap();
    assert_eq!(
        shared.borrow().layout_events.last().unwrap().payload["zones"][0]["visible"],
        false
    );

    app.apply(vec![Effect::Publish(BusEvent {
        name: "pane.exited".into(),
        payload: serde_json::json!({ "slot": slot }),
    })]);
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.focus, Some(SlotId(1)));
    assert!(!app.instances.contains_key(&SlotId(slot)));
    assert!(!app.should_exit());
}

#[cfg(feature = "mod-shell")]
#[test]
fn tab_new_merges_instance_config_without_changing_module_defaults() {
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir().join(format!("term-app-tab-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    let output = dir.join("child.txt");
    let script = format!(
        "printf '%s|%s' \"$PWD\" \"${{X-unset}}\" > '{}'; sleep 0.1",
        output.display()
    );
    let global_shell = serde_json::json!({
        "program": "sh",
        "args": ["-c", script],
        "env": {"GLOBAL": "unchanged", "X": "unset"}
    });
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout.center = "tabs(probe)".into();
    loaded.config.window.padding = 0.0;
    loaded
        .config
        .modules
        .insert("shell".into(), global_shell.clone());
    let (values, _) = term_config::load_theme(std::path::Path::new("/nonexistent"), "nocturno");
    loaded.theme_values = values;
    let mut app = App::new(
        vec![
            Box::new(ProbeModule {
                shared: shared.clone(),
                subscribe_layout: true,
                tabs_component: false,
            }),
            Box::new(mod_shell::ShellModule::default()),
        ],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();

    for invalid_json in ["{", "[]", "42"] {
        let invalid = Command::new("tab.new", vec!["shell".into(), invalid_json.to_owned()]);
        assert!(app.run(invalid).is_err());
        assert_eq!(app.tab_count(), 1);
    }
    let missing = dir.join("missing");
    let invalid_cwd = serde_json::json!({"cwd": missing}).to_string();
    assert!(
        app.run(Command::new("tab.new", vec!["shell".into(), invalid_cwd]))
            .is_err()
    );
    assert_eq!(app.tab_count(), 1);

    let override_json = serde_json::json!({
        "cwd": dir,
        "env": {"X": "1"},
        "title": "Agent shell"
    })
    .to_string();
    app.run(Command::new("tab.new", vec!["shell".into(), override_json]))
        .unwrap();
    assert_eq!(app.config().module("shell"), &global_shell);
    let event = shared.borrow().layout_events.last().unwrap().clone();
    assert_eq!(event.payload["tabs"][1]["title"], "Agent shell");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !output.exists() && Instant::now() < deadline {
        app.frame(SIZE);
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = fs::read_to_string(&output).expect("PTY child did not write its cwd and env");
    assert_eq!(result, format!("{}|1", dir.display()));
    assert_eq!(app.config().module("shell"), &global_shell);

    fs::remove_file(&output).unwrap();
    app.run(Command::new("tab.new", vec!["shell".into()]))
        .unwrap();
    assert_eq!(app.tab_count(), 3);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !output.exists() && Instant::now() < deadline {
        app.frame(SIZE);
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = fs::read_to_string(&output).expect("default shell did not start");
    assert_eq!(
        result,
        format!("{}|unset", std::env::current_dir().unwrap().display())
    );
    assert_eq!(app.config().module("shell"), &global_shell);
    drop(app);
    fs::remove_dir_all(dir).unwrap();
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
        "[layout]\ncenter = \"panel\"\nleft = { component = \"sidebar\", width = 50, visible = false }\n\n[keys]\n\"ctrl+shift+n\" = \"tab.new\"\n",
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
    app.input(key("ctrl+shift+n"));
    assert_eq!(app.tab_count(), 2);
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
        vec![Box::new(ProbeModule {
            shared: shared.clone(),
            subscribe_layout: false,
            tabs_component: false,
        })],
        Loaded::default(),
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.set_cell(Size::new(9.0, 18.0));
    app.run(Command::parse("layout.overlay panel").unwrap())
        .unwrap();
    assert_eq!(log(&shared)[0], "create panel 9.0x18.0");
}

type Seen = Rc<RefCell<(Vec<String>, Option<Waker>)>>;

struct Background(Seen);

impl Module for Background {
    fn name(&self) -> &'static str {
        "background"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.subscribe("app.sync");
    }

    fn create(
        &mut self,
        _: &str,
        _: &serde_json::Value,
        _: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        None
    }

    fn command(&mut self, _: &Command, _: &mut Ctx) -> Result<(), String> {
        Err("none".into())
    }

    fn on_bus(&mut self, ev: &BusEvent, _: &mut Ctx) {
        self.0.borrow_mut().0.push(ev.name.clone());
    }

    fn start(&mut self, config: &serde_json::Value, cx: &mut Ctx) {
        let mut seen = self.0.borrow_mut();
        seen.0.push(format!("start {config}"));
        seen.1 = Some(cx.waker());
    }
}

#[test]
fn modules_without_components_start_with_config_and_sync_when_woken() {
    let seen = Seen::default();
    let mut loaded = Loaded::default();
    loaded
        .config
        .modules
        .insert("background".into(), serde_json::json!({"every": 5}));
    let mut app = App::new(
        vec![Box::new(Background(seen.clone()))],
        loaded,
        PathBuf::from("/nonexistent"),
        Waker::new(|| {}),
    );
    app.start();
    assert_eq!(seen.borrow().0, [r#"start {"every":5}"#]);

    app.sync_woken_components();
    assert_eq!(seen.borrow().0.len(), 1);

    let waker = seen.borrow().1.clone().unwrap();
    waker.wake();
    app.sync_woken_components();
    assert_eq!(seen.borrow().0.last().unwrap(), "app.sync");
    app.sync_woken_components();
    assert_eq!(seen.borrow().0.len(), 2);
}

#[test]
fn focusing_a_pane_by_slot_switches_to_its_tab() {
    let (mut app, _) = app_with(with_sidebar(), &[]);
    app.run(Command::parse("pane.split right").unwrap())
        .unwrap();
    let target = app.focus.unwrap();
    app.run(Command::parse("tab.new").unwrap()).unwrap();
    assert_eq!(app.active_tab(), Some(1));

    app.run(Command::parse(&format!("pane.focus {}", target.0)).unwrap())
        .unwrap();
    assert_eq!(app.active_tab(), Some(0));
    assert_eq!(app.focus, Some(target));
    assert!(app.run(Command::parse("pane.focus 999").unwrap()).is_err());
}

struct FontProbe(Rc<RefCell<Vec<BusEvent>>>);

impl Module for FontProbe {
    fn name(&self) -> &'static str {
        "font-probe"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.subscribe("font.changed");
    }

    fn create(
        &mut self,
        _: &str,
        _: &serde_json::Value,
        _: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        None
    }

    fn command(&mut self, _: &Command, _: &mut Ctx) -> Result<(), String> {
        Ok(())
    }

    fn on_bus(&mut self, ev: &BusEvent, _: &mut Ctx) {
        self.0.borrow_mut().push(ev.clone());
    }
}

#[test]
fn font_size_updates_cell_publishes_on_change_and_rejects_invalid() {
    let dir = std::env::temp_dir().join(format!("term-app-font-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.toml"), "[font]\nsize = 14\n").unwrap();

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new(
        vec![
            Box::new(ProbeModule {
                shared: Shared::default(),
                subscribe_layout: false,
                tabs_component: false,
            }),
            Box::new(FontProbe(events.clone())),
        ],
        term_config::load(&dir),
        dir.clone(),
        Waker::new(|| {}),
    );
    app.start();
    assert!(events.borrow().is_empty());

    app.run(Command::parse("font.size 20").unwrap()).unwrap();
    assert_eq!(app.font().size, 20.0);
    assert_eq!(events.borrow().len(), 1);
    let cell_20 = events.borrow()[0].payload.clone();
    assert!(cell_20["cell_width"].as_f64().unwrap() > 0.0);
    assert!(cell_20["cell_height"].as_f64().unwrap() > 0.0);
    assert_eq!(
        app.cell
            .map(|c| serde_json::json!({"cell_width": c.w, "cell_height": c.h})),
        Some(cell_20.clone())
    );

    app.run(Command::parse("font.size 20").unwrap()).unwrap();
    assert_eq!(events.borrow().len(), 1);

    app.run(Command::parse("font.size +2").unwrap()).unwrap();
    assert_eq!(app.font().size, 22.0);
    assert_eq!(events.borrow().len(), 2);
    assert!(
        events.borrow()[1].payload["cell_width"].as_f64().unwrap()
            > cell_20["cell_width"].as_f64().unwrap()
    );

    app.run(Command::parse("font.size -2").unwrap()).unwrap();
    assert_eq!(app.font().size, 20.0);
    assert_eq!(events.borrow().len(), 3);
    assert_eq!(events.borrow()[2].payload, cell_20);

    app.run(Command::parse("font.size reset").unwrap()).unwrap();
    assert_eq!(app.font().size, 14.0);
    assert_eq!(events.borrow().len(), 4);

    app.run(Command::parse("font.size reset").unwrap()).unwrap();
    assert_eq!(events.borrow().len(), 4);

    for bad in [
        "font.size 5",
        "font.size 73",
        "font.size +100",
        "font.size -100",
        "font.size abc",
        "font.size NaN",
        "font.size inf",
    ] {
        assert!(app.run(Command::parse(bad).unwrap()).is_err(), "{bad}");
    }
    assert!(app.run(Command::new("font.size", vec![])).is_err());
    assert_eq!(app.font().size, 14.0);
    assert_eq!(events.borrow().len(), 4);

    app.reload_config();
    assert_eq!(events.borrow().len(), 4);

    fs::write(dir.join("config.toml"), "[font]\nsize = 18\n").unwrap();
    app.reload_config();
    assert_eq!(app.font().size, 18.0);
    assert_eq!(events.borrow().len(), 5);
    assert!(
        events.borrow()[4].payload["cell_height"].as_f64().unwrap()
            > events.borrow()[3].payload["cell_height"].as_f64().unwrap()
    );

    for (key, _) in term_platform::default_keys() {
        assert!(KeyChord::parse(key).is_some(), "bad default key {key}");
    }
    let (plus_key, _) = term_platform::default_keys()
        .iter()
        .find(|(_, cmd)| *cmd == "font.size +1")
        .unwrap();
    let plus = KeyChord::parse(plus_key).unwrap();
    app.input(Event::Key(KeyEvent {
        key: plus.key,
        mods: plus.mods,
        pressed: true,
        repeat: false,
    }));
    assert_eq!(app.font().size, 19.0);
    assert_eq!(events.borrow().len(), 6);

    let _ = fs::remove_dir_all(dir);
}

struct PrefixProbe(Shared);

impl Module for PrefixProbe {
    fn name(&self) -> &'static str {
        "pfx"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.command_prefix("lua.");
        reg.command_prefix("probe.");
        reg.subscribe("*");
    }

    fn create(
        &mut self,
        _: &str,
        _: &serde_json::Value,
        _: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        None
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        self.0
            .borrow_mut()
            .log
            .push(format!("pfx {} {}", cmd.name, cmd.args.join(" ")));
        if cmd.name == "lua.bind" {
            let chord = KeyChord::parse(&cmd.args[0]).ok_or("bad chord")?;
            let bound = Command::parse(&cmd.args[1..].join(" ")).ok_or("bad command")?;
            cx.effect(Effect::BindKey(chord, bound));
        }
        Ok(())
    }

    fn on_bus(&mut self, ev: &BusEvent, _: &mut Ctx) {
        self.0.borrow_mut().log.push(format!("pfx bus {}", ev.name));
    }
}

fn app_with_prefix(config_dir: PathBuf, keys: &[(&str, &str)]) -> (App, Shared) {
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout = with_sidebar();
    loaded.config.keys = keys
        .iter()
        .map(|(k, c)| (KeyChord::parse(k).unwrap(), Command::parse(c).unwrap()))
        .collect();
    let mut app = App::new(
        vec![
            Box::new(ProbeModule {
                shared: shared.clone(),
                subscribe_layout: false,
                tabs_component: false,
            }),
            Box::new(PrefixProbe(shared.clone())),
        ],
        loaded,
        config_dir,
        Waker::new(|| {}),
    );
    app.start();
    shared.borrow_mut().log.clear();
    (app, shared)
}

#[test]
fn prefix_commands_go_to_their_module_unless_an_exact_owner_exists() {
    let (mut app, s) = app_with_prefix(PathBuf::from("/nonexistent"), &[]);
    app.run(Command::parse("probe.ping").unwrap()).unwrap();
    app.run(Command::parse("probe.other").unwrap()).unwrap();
    app.run(Command::parse("lua.hola x").unwrap()).unwrap();
    assert!(app.run(Command::parse("nope.x").unwrap()).is_err());
    let cmds: Vec<_> = log(&s)
        .into_iter()
        .filter(|l| !l.starts_with("pfx bus"))
        .collect();
    assert_eq!(
        cmds,
        ["cmd probe.ping", "pfx probe.other ", "pfx lua.hola x"]
    );
}

#[test]
fn star_subscriber_receives_every_published_event() {
    let (mut app, s) = app_with_prefix(PathBuf::from("/nonexistent"), &[]);
    app.run(Command::parse("probe.chain").unwrap()).unwrap();
    let l = log(&s);
    assert!(l.contains(&"pfx bus probe.done".to_owned()), "{l:?}");
}

#[test]
fn runtime_keys_lose_to_config_keys_and_are_cleared_on_reload() {
    let dir = std::env::temp_dir().join(format!("term-app-bindkey-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("config.toml"),
        "[layout]\ncenter = \"tabs(probe)\"\nleft = { component = \"sidebar\", width = 100 }\n\n[keys]\n\"ctrl+p\" = \"layout.toggle sidebar\"\n",
    )
    .unwrap();
    let (mut app, s) = app_with_prefix(dir.clone(), &[("ctrl+p", "layout.toggle sidebar")]);
    app.run(Command::parse("lua.bind ctrl+p probe.other").unwrap())
        .unwrap();
    app.run(Command::parse("lua.bind ctrl+k probe.other").unwrap())
        .unwrap();
    app.run(Command::parse("lua.bind ctrl+k probe.ping").unwrap())
        .unwrap();
    log(&s);
    app.input(key("ctrl+k"));
    assert_eq!(log(&s), ["cmd probe.ping"]);
    app.input(key("ctrl+p"));
    assert!(!app.layout.zones[0].visible);
    assert!(log(&s).iter().all(|l| l.starts_with("pfx bus")));

    app.reload_config();
    fs::remove_dir_all(&dir).unwrap();
    log(&s);
    app.input(key("ctrl+k"));
    assert_eq!(log(&s), ["probe key focused=true"]);
}

#[cfg(feature = "script")]
#[test]
fn init_lua_commands_and_keys_work_through_the_app() {
    let dir = std::env::temp_dir().join(format!("term-app-script-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("config.toml"),
        "[layout]\ncenter = \"tabs(probe)\"\nleft = { component = \"sidebar\", width = 100 }\n\n[keys]\n\"ctrl+p\" = \"probe.ping\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("init.lua"),
        r#"term.command("hola", "test", function(args) term.run("probe.chain " .. args[1]) end)
term.on("probe.done", function() term.run("layout.toggle sidebar") end)
term.key("ctrl+k", "lua.hola k")
term.key("ctrl+p", "lua.hola p")"#,
    )
    .unwrap();
    let shared = Shared::default();
    let mut loaded = Loaded::default();
    loaded.config.layout = with_sidebar();
    loaded.config.keys = vec![(
        KeyChord::parse("ctrl+p").unwrap(),
        Command::parse("probe.ping").unwrap(),
    )];
    let mut app = App::new(
        vec![
            Box::new(ProbeModule {
                shared: shared.clone(),
                subscribe_layout: false,
                tabs_component: false,
            }),
            Box::new(mod_script::ScriptModule::new(dir.join("init.lua"))),
        ],
        loaded,
        dir.clone(),
        Waker::new(|| {}),
    );
    app.start();
    let settle = |app: &mut App, done: &dyn Fn(&App) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(app) {
            assert!(std::time::Instant::now() < deadline, "timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.sync_woken_components();
        }
    };
    settle(&mut app, &|a| a.runtime_keys.len() == 2);
    log(&shared);
    assert!(app.command_specs().iter().any(|s| s.name == "lua."));

    app.run(Command::parse("lua.hola x").unwrap()).unwrap();
    settle(&mut app, &|a| !a.layout.zones[0].visible);
    assert!(log(&shared).contains(&"cmd probe.chain".to_owned()));

    let state = dir.join("ipc");
    let (tx, rx) = mpsc::channel();
    let server =
        term_ipc::Server::start(&state, app.command_specs(), tx, Waker::new(|| {})).unwrap();
    let sock = server.socket_path().to_owned();
    let client = std::thread::spawn(move || {
        let mut c = term_ipc::Client::connect(&sock).unwrap();
        c.run("lua.hola", &["ipc".into()])
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !client.is_finished() {
        assert!(std::time::Instant::now() < deadline, "ipc timed out");
        app.serve(&rx);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    client.join().unwrap().unwrap();
    drop(server);
    settle(&mut app, &|a| a.layout.zones[0].visible);
    log(&shared);

    app.input(key("ctrl+k"));
    settle(&mut app, &|a| !a.layout.zones[0].visible);
    app.input(key("ctrl+p"));
    assert_eq!(log(&shared).last().unwrap(), "cmd probe.ping");

    fs::write(
        dir.join("init.lua"),
        r#"term.command("nuevo", "test", function() term.run("probe.ping") end)
term.key("ctrl+j", "lua.nuevo")"#,
    )
    .unwrap();
    app.reload_config();
    settle(&mut app, &|a| a.runtime_keys.len() == 1);
    log(&shared);
    assert!(app.run(Command::parse("lua.hola x").unwrap()).is_err());
    app.input(key("ctrl+k"));
    assert_eq!(log(&shared), ["probe key focused=true"]);
    app.input(key("ctrl+j"));
    settle(&mut app, &|_| !shared.borrow().log.is_empty());
    assert_eq!(log(&shared), ["cmd probe.ping"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn content_area_reserves_top_inset() {
    let size = Size::new(800.0, 600.0);
    assert_eq!(
        content_area(size, 8.0, 0.0),
        Rect::new(8.0, 8.0, 784.0, 584.0)
    );
    assert_eq!(
        content_area(size, 8.0, 28.0),
        Rect::new(8.0, 36.0, 784.0, 556.0)
    );
    assert_eq!(content_area(size, 0.0, 700.0).h, 0.0);
}
