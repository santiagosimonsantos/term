use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mod_video::VideoModule;
use mod_video::cast::{CastEventKind, CastRecording};
use mod_video::player::{Cast, ManualClock, PlaybackState, vt_palette};
use serde_json::json;
use term_core::{
    BusEvent, Color, Command, Component, Ctx, Effect, Event, Handled, Key, KeyEvent, Mods, Module,
    NamedKey, Prim, Rect, Registry, Scene, Size, SlotId, Theme, ThemeValue, Waker,
};
use term_vt::Vt;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn test_theme() -> Theme {
    let mut reg = Registry::default();
    let mut module = VideoModule::default();
    module.register(&mut reg.for_module(0, "video"));

    let mut values = HashMap::new();
    let base = [
        ("terminal.foreground", Color::rgb8(214, 214, 214)),
        ("terminal.background", Color::rgb8(13, 13, 15)),
        ("terminal.cursor", Color::rgb8(245, 169, 127)),
        ("ui.fg", Color::rgb8(214, 214, 214)),
        ("ui.muted", Color::rgb8(122, 127, 138)),
        ("ui.surface", Color::rgb8(22, 22, 26)),
        ("ui.border.idle", Color::rgb8(38, 38, 43)),
    ];
    for (k, c) in base {
        values.insert(k.to_owned(), ThemeValue::Color(c));
    }
    for i in 0..8 {
        values.insert(
            format!("terminal.ansi.{i}"),
            ThemeValue::Color(Color::rgb8((i * 30 + 20) as u8, 120, 180)),
        );
        values.insert(
            format!("terminal.bright.{i}"),
            ThemeValue::Color(Color::rgb8((i * 30 + 40) as u8, 180, 220)),
        );
    }
    let theme = Theme::new(values, &reg.tokens);
    assert!(theme.missing(&reg.tokens).is_empty());
    theme
}

fn key_ev(key: Key, mods: Mods) -> Event {
    Event::Key(KeyEvent {
        key,
        mods,
        pressed: true,
        repeat: false,
    })
}

fn noop_cx() -> Ctx {
    Ctx::new(Some(SlotId(1)), true, Waker::new(|| {}))
}

fn scene_texts(scene: &Scene) -> Vec<String> {
    scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn direct_vt_grid(
    recording: &CastRecording,
    until: Option<Duration>,
    theme: &Theme,
) -> term_core::CellGrid {
    let mut vt = Vt::new(recording.cols, recording.rows, 0);
    for ev in &recording.events {
        if let Some(limit) = until
            && ev.time > limit
        {
            break;
        }
        match &ev.kind {
            CastEventKind::Output(bytes) => vt.feed(bytes),
            CastEventKind::Resize { cols, rows } => vt.resize(*cols, *rows),
        }
    }
    vt.grid(&vt_palette(theme))
}

#[test]
fn parse_v2_absolute_timestamps_and_ignored_events() {
    let rec = CastRecording::from_file(&fixture("demo_v2.cast")).unwrap();
    assert_eq!(rec.version, 2);
    assert_eq!((rec.cols, rec.rows), (50, 12));
    assert_eq!(rec.title.as_deref(), Some("demo cast v2"));
    assert_eq!(rec.events.len(), 5);
    assert_eq!(rec.events[0].time, Duration::ZERO);
    assert_eq!(rec.events[1].time, Duration::from_millis(1500));
    assert_eq!(rec.events[2].time, Duration::from_secs(3));
    assert_eq!(rec.events[3].time, Duration::from_millis(6500));
    assert_eq!(rec.events[4].time, Duration::from_secs(8));
    assert_eq!(rec.duration, Duration::from_secs(8));
}

#[test]
fn parse_v3_relative_timestamps_resize_and_comments() {
    let rec = CastRecording::from_file(&fixture("demo_v3.cast")).unwrap();
    assert_eq!(rec.version, 3);
    assert_eq!((rec.cols, rec.rows), (40, 10));
    assert_eq!(rec.title.as_deref(), Some("demo cast v3"));
    assert_eq!(rec.events.len(), 4);
    assert_eq!(rec.events[0].time, Duration::from_millis(500));
    assert_eq!(rec.events[1].time, Duration::from_secs(2));
    assert_eq!(rec.events[2].time, Duration::from_secs(3));
    assert_eq!(
        rec.events[2].kind,
        CastEventKind::Resize { cols: 60, rows: 18 }
    );
    assert_eq!(rec.events[3].time, Duration::from_millis(3500));
    assert_eq!(rec.duration, Duration::from_millis(3500));

    let v3_top_level = "{\"version\": 3, \"width\": 80, \"height\": 24}\n[0.25, \"o\", \"ok\"]\n";
    let rec2 = CastRecording::parse(v3_top_level).unwrap();
    assert_eq!((rec2.cols, rec2.rows), (80, 24));
    assert_eq!(rec2.events[0].time, Duration::from_millis(250));
}

#[test]
fn parse_rejects_invalid_headers_and_events() {
    assert!(CastRecording::parse("").is_err());
    assert!(CastRecording::parse("{\"version\": 1, \"width\": 80, \"height\": 24}").is_err());
    assert!(CastRecording::parse("{\"version\": 2, \"width\": 0, \"height\": 24}").is_err());
    assert!(
        CastRecording::parse(
            "{\"version\": 2, \"width\": 80, \"height\": 24}\n[1.0, \"r\", \"bad\"]"
        )
        .is_err()
    );
}

#[test]
fn final_grid_matches_direct_term_vt_and_after_backward_seek() {
    let theme = test_theme();
    let rec = CastRecording::from_file(&fixture("demo_v2.cast")).unwrap();
    let expected_final = direct_vt_grid(&rec, None, &theme);
    let expected_at_3s = direct_vt_grid(&rec, Some(Duration::from_secs(3)), &theme);

    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let mut cast = Cast::with_clock(rec, clock.clone(), Size::new(8.0, 16.0), None);

    for step in 1..=8 {
        clock.set(Duration::from_secs(step));
        cast.tick();
    }
    assert_eq!(cast.state(), Some(PlaybackState::Ended));
    assert_eq!(cast.grid(&theme).unwrap(), expected_final);

    let mut cx = noop_cx();
    assert_eq!(
        cast.on_event(&key_ev(Key::Named(NamedKey::Left), Mods::NONE), &mut cx),
        Handled::Yes
    );
    assert_eq!(cast.state(), Some(PlaybackState::Playing));
    assert_eq!(cast.grid(&theme).unwrap(), expected_at_3s);

    clock.advance(Duration::from_secs(5));
    cast.tick();
    assert_eq!(cast.state(), Some(PlaybackState::Ended));
    assert_eq!(cast.grid(&theme).unwrap(), expected_final);
}

#[test]
fn resize_event_updates_grid_and_reverts_on_backward_seek() {
    let theme = test_theme();
    let raw = "{\"version\": 2, \"width\": 30, \"height\": 8}\n\
               [0.0, \"o\", \"before\\r\\n\"]\n\
               [6.0, \"r\", \"60x20\"]\n\
               [7.0, \"o\", \"after resize\"]\n";
    let rec = CastRecording::parse(raw).unwrap();
    let expected_before = direct_vt_grid(&rec, Some(Duration::from_secs(2)), &theme);
    let expected_after = direct_vt_grid(&rec, None, &theme);

    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let mut cast = Cast::with_clock(rec, clock.clone(), Size::new(8.0, 16.0), None);
    let g0 = cast.grid(&theme).unwrap();
    assert_eq!((g0.cols, g0.rows), (30, 8));
    assert_eq!(g0, expected_before);

    clock.set(Duration::from_secs(7));
    cast.tick();
    let g1 = cast.grid(&theme).unwrap();
    assert_eq!((g1.cols, g1.rows), (60, 20));
    assert_eq!(g1, expected_after);

    let mut cx = noop_cx();
    cast.on_event(&key_ev(Key::Named(NamedKey::Left), Mods::NONE), &mut cx);
    let g_back = cast.grid(&theme).unwrap();
    assert_eq!((g_back.cols, g_back.rows), (30, 8));
    assert_eq!(g_back, expected_before);
}

#[test]
fn speed_controls_scale_clock_and_clamp_between_quarter_and_quadruple() {
    let raw = "{\"version\": 2, \"width\": 40, \"height\": 8}\n\
               [4.0, \"o\", \"step1\"]\n\
               [8.0, \"o\", \"step2\"]\n";
    let rec = CastRecording::parse(raw).unwrap();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let mut cast = Cast::with_clock(rec, clock.clone(), Size::new(8.0, 16.0), None);
    let mut cx = noop_cx();

    assert_eq!(cast.speed(), Some(1.0));
    cast.on_event(&key_ev(Key::Char('+'), Mods::SHIFT), &mut cx);
    assert_eq!(cast.speed(), Some(2.0));

    clock.advance(Duration::from_millis(1900));
    assert!(!cast.tick());
    clock.advance(Duration::from_millis(100));
    assert!(cast.tick());
    assert_eq!(cast.state(), Some(PlaybackState::Playing));

    cast.on_event(&key_ev(Key::Char('+'), Mods::NONE), &mut cx);
    assert_eq!(cast.speed(), Some(4.0));
    cast.on_event(&key_ev(Key::Char('+'), Mods::NONE), &mut cx);
    assert_eq!(cast.speed(), Some(4.0));

    for _ in 0..5 {
        cast.on_event(&key_ev(Key::Char('-'), Mods::NONE), &mut cx);
    }
    assert_eq!(cast.speed(), Some(0.25));

    clock.advance(Duration::from_secs(15));
    assert!(!cast.tick());
    clock.advance(Duration::from_secs(1));
    assert!(cast.tick());
    assert_eq!(cast.state(), Some(PlaybackState::Ended));
}

#[test]
fn paused_and_ended_produce_zero_frames() {
    let theme = test_theme();
    let raw = "{\"version\": 2, \"width\": 40, \"height\": 8}\n\
               [0.0, \"o\", \"start\"]\n\
               [2.0, \"o\", \" end\"]\n";
    let rec = CastRecording::parse(raw).unwrap();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let mut cast = Cast::with_clock(rec, clock.clone(), Size::new(8.0, 16.0), None);
    let mut cx = noop_cx();
    let area = Rect::new(0.0, 0.0, 400.0, 200.0);

    let mut scene = Scene::default();
    cast.draw(area, &mut scene, &theme);
    assert!(!cast.damaged());

    assert_eq!(
        cast.on_event(&key_ev(Key::Named(NamedKey::Space), Mods::NONE), &mut cx),
        Handled::Yes
    );
    assert_eq!(cast.state(), Some(PlaybackState::Paused));
    assert!(cast.damaged());
    assert_eq!(cast.next_wake_delay(), None);

    scene.clear();
    cast.draw(area, &mut scene, &theme);
    assert!(!cast.damaged());
    assert!(scene_texts(&scene).iter().any(|t| t.contains("Pausa")));

    clock.advance(Duration::from_secs(120));
    assert!(!cast.tick());
    assert!(!cast.damaged());
    assert_eq!(cast.next_wake_delay(), None);

    cast.on_event(&key_ev(Key::Named(NamedKey::Space), Mods::NONE), &mut cx);
    assert_eq!(cast.state(), Some(PlaybackState::Playing));
    clock.advance(Duration::from_secs(2));
    assert!(cast.tick());
    assert_eq!(cast.state(), Some(PlaybackState::Ended));

    scene.clear();
    cast.draw(area, &mut scene, &theme);
    assert!(!cast.damaged());
    assert!(scene_texts(&scene).iter().any(|t| t.contains("Fin")));
    assert_eq!(cast.next_wake_delay(), None);

    clock.advance(Duration::from_secs(120));
    assert!(!cast.tick());
    assert!(!cast.damaged());
    assert_eq!(cast.next_wake_delay(), None);
}

#[test]
fn module_disabled_by_default_and_cast_open_opens_tab_when_enabled() {
    let mut module = VideoModule::default();
    let mut reg = Registry::default();
    module.register(&mut reg.for_module(0, "video"));
    assert_eq!(reg.component_owner("cast"), Some(0));
    assert_eq!(reg.command_owner("cast.open"), Some(0));

    let mut cx = noop_cx();
    module.start(&json!({}), &mut cx);
    assert!(!module.is_enabled());
    assert!(
        module
            .command(&Command::new("cast.open", vec!["x.cast".into()]), &mut cx)
            .is_err()
    );
    assert!(
        module
            .create("cast", &json!({"file": "x.cast"}), &mut cx)
            .is_none()
    );

    module.start(&json!({"enabled": true}), &mut cx);
    assert!(module.is_enabled());
    assert!(
        module
            .command(&Command::new("cast.open", vec![]), &mut cx)
            .is_err()
    );
    module
        .command(
            &Command::new("cast.open", vec!["/tmp/demo.cast".into()]),
            &mut cx,
        )
        .unwrap();
    let effects = cx.take_effects();
    assert_eq!(
        effects,
        vec![Effect::Run(Command::new(
            "tab.new",
            vec!["cast".into(), "{\"file\":\"/tmp/demo.cast\"}".into()],
        ))]
    );
}

#[test]
fn unreadable_file_shows_error_panel_without_panicking() {
    let theme = test_theme();
    let mut module = VideoModule::default();
    let mut cx = noop_cx();
    module.start(&json!({"enabled": true}), &mut cx);

    let mut comp = module
        .create(
            "cast",
            &json!({"file": "/definitely/does/not/exist/missing.cast"}),
            &mut cx,
        )
        .expect("cast component should still open with error panel");
    assert!(comp.damaged());

    let mut scene = Scene::default();
    comp.draw(Rect::new(0.0, 0.0, 500.0, 200.0), &mut scene, &theme);
    assert!(!comp.damaged());
    let texts = scene_texts(&scene);
    assert!(texts.iter().any(|t| t.contains("No se pudo abrir")));

    assert_eq!(
        comp.on_event(
            &Event::Bus(BusEvent {
                name: "font.changed".into(),
                payload: json!({"cell_width": 10.0, "cell_height": 20.0}),
            }),
            &mut cx,
        ),
        Handled::Yes
    );
    assert!(comp.damaged());
}

#[test]
fn forward_seek_and_modifiers_and_thread_waker_cleanup() {
    use std::sync::mpsc;

    use mod_video::player::SystemClock;

    let theme = test_theme();
    let raw = "{\"version\": 2, \"width\": 40, \"height\": 8}\n\
               [0.0, \"o\", \"a\"]\n\
               [4.0, \"o\", \"b\"]\n\
               [10.0, \"o\", \"c\"]\n";
    let rec = CastRecording::parse(raw).unwrap();
    let expected_at_5s = direct_vt_grid(&rec, Some(Duration::from_secs(5)), &theme);

    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let mut cast = Cast::with_clock(rec, clock, Size::new(8.0, 16.0), None);
    let mut cx = noop_cx();

    assert_eq!(
        cast.on_event(&key_ev(Key::Char('+'), Mods::CTRL), &mut cx),
        Handled::No
    );
    assert_eq!(
        cast.on_event(&key_ev(Key::Char('-'), Mods::CTRL), &mut cx),
        Handled::No
    );
    assert_eq!(
        cast.on_event(&key_ev(Key::Named(NamedKey::Right), Mods::NONE), &mut cx),
        Handled::Yes
    );
    assert_eq!(cast.grid(&theme).unwrap(), expected_at_5s);

    let short = "{\"version\": 2, \"width\": 40, \"height\": 8}\n\
                 [0.0, \"o\", \"a\"]\n\
                 [0.001, \"o\", \"b\"]\n";
    let short_rec = CastRecording::parse(short).unwrap();
    let expected_short = direct_vt_grid(&short_rec, None, &theme);
    let (tx, rx) = mpsc::channel();
    let waker = Waker::new(move || {
        let _ = tx.send(());
    });
    let live = Cast::with_clock(
        short_rec,
        Arc::new(SystemClock::new()),
        Size::new(8.0, 16.0),
        Some(waker),
    );
    rx.recv_timeout(Duration::from_secs(2))
        .expect("clock thread should wake on completion");
    assert_eq!(live.state(), Some(PlaybackState::Ended));
    assert_eq!(live.grid(&theme).unwrap(), expected_short);
    drop(live);
}
