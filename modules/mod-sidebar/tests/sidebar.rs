use std::collections::HashMap;

use mod_sidebar::SidebarModule;
use serde_json::{Value, json};
use term_core::{
    BusEvent, Color, Command, Component, Ctx, Effect, Event, Handled, Mods, Module, MouseButton,
    MouseEvent, MouseKind, Point, Prim, Rect, Registry, Scene, ScrollUnit, SlotId, Theme,
    ThemeValue, Waker,
};
use term_widgets::TextMetrics;

fn c(r: u8, g: u8, b: u8) -> Color {
    Color::rgb8(r, g, b)
}

fn test_theme(reg: &Registry) -> Theme {
    let entries: &[(&str, ThemeValue)] = &[
        ("ui.bg", ThemeValue::Color(c(16, 16, 18))),
        ("ui.fg", ThemeValue::Color(c(214, 214, 214))),
        ("ui.surface", ThemeValue::Color(c(22, 22, 26))),
        ("ui.muted", ThemeValue::Color(c(122, 127, 138))),
        ("ui.accent", ThemeValue::Color(c(245, 169, 127))),
        ("ui.sidebar.bg", ThemeValue::Color(c(20, 20, 23))),
        ("ui.sidebar.fg", ThemeValue::Color(c(192, 192, 192))),
        ("ui.sidebar.opacity", ThemeValue::Number(1.0)),
        ("ui.border.idle", ThemeValue::Color(c(42, 42, 48))),
        ("ui.border.focus", ThemeValue::Color(c(245, 169, 127))),
        ("ui.tab.active", ThemeValue::Color(c(30, 30, 36))),
        ("ui.tab.idle", ThemeValue::Color(c(20, 20, 23))),
        ("ui.tab.fg", ThemeValue::Color(c(122, 127, 138))),
        ("ui.tab.active_fg", ThemeValue::Color(c(220, 225, 230))),
        ("agents.state.working", ThemeValue::Color(c(97, 175, 239))),
        ("agents.state.waiting", ThemeValue::Color(c(229, 192, 123))),
        ("agents.state.error", ThemeValue::Color(c(224, 108, 117))),
        ("agents.state.done", ThemeValue::Color(c(152, 195, 121))),
    ];
    let map: HashMap<String, ThemeValue> =
        entries.iter().map(|&(k, v)| (k.to_string(), v)).collect();
    Theme::new(map, &reg.tokens)
}

fn setup() -> (Box<dyn Component>, Registry, Theme) {
    let mut mod_sidebar = SidebarModule;
    let mut reg = Registry::default();
    mod_sidebar.register(&mut reg.for_module(0, mod_sidebar.name()));
    let mut cx = Ctx::new(Some(SlotId(9)), false, Waker::new(|| {}));
    let comp = mod_sidebar
        .create(
            "sidebar",
            &json!({ "cell_width": 8.0, "cell_height": 16.0 }),
            &mut cx,
        )
        .expect("sidebar component");
    let theme = test_theme(&reg);
    (comp, reg, theme)
}

fn send_layout(comp: &mut dyn Component, payload: Value) {
    let mut cx = Ctx::new(Some(SlotId(9)), false, Waker::new(|| {}));
    let handled = comp.on_event(
        &Event::Bus(BusEvent {
            name: "layout.changed".into(),
            payload,
        }),
        &mut cx,
    );
    assert_eq!(handled, Handled::Yes);
}

fn assert_scene_within(scene: &Scene, area: Rect, metrics: TextMetrics) {
    let eps = 0.01;
    for prim in &scene.prims {
        match prim {
            Prim::Rect { rect, .. } => {
                assert!(rect.x >= area.x - eps && rect.y >= area.y - eps);
                assert!(rect.x + rect.w <= area.x + area.w + eps);
                assert!(rect.y + rect.h <= area.y + area.h + eps);
            }
            Prim::Line { from, to, .. } => {
                assert!(from.x >= area.x - eps && from.x <= area.x + area.w + eps);
                assert!(to.x >= area.x - eps && to.x <= area.x + area.w + eps);
                assert!(from.y >= area.y - eps && from.y <= area.y + area.h + eps);
                assert!(to.y >= area.y - eps && to.y <= area.y + area.h + eps);
            }
            Prim::Text { pos, text, style } => {
                let scale = style.size / metrics.font_size();
                let cw = metrics.cell_width * scale;
                let th = metrics.cell_height * scale;
                let tw = text.chars().count() as f32 * cw;
                assert!(pos.x >= area.x - eps && pos.x + tw <= area.x + area.w + eps);
                assert!(pos.y >= area.y - eps && pos.y + th <= area.y + area.h + eps);
            }
            _ => {}
        }
    }
}

fn click_at(comp: &mut dyn Component, pos: Point) -> Vec<Command> {
    let mut cx = Ctx::new(Some(SlotId(9)), true, Waker::new(|| {}));
    comp.on_event(
        &Event::Mouse(MouseEvent {
            pos,
            kind: MouseKind::Down(MouseButton::Left),
            mods: Mods::NONE,
        }),
        &mut cx,
    );
    cx.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Run(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

fn wheel(comp: &mut dyn Component, dy: f32) {
    let mut cx = Ctx::new(Some(SlotId(9)), false, Waker::new(|| {}));
    let handled = comp.on_event(
        &Event::Mouse(MouseEvent {
            pos: Point::new(20.0, 20.0),
            kind: MouseKind::Wheel {
                dx: 0.0,
                dy,
                unit: ScrollUnit::Lines,
            },
            mods: Mods::NONE,
        }),
        &mut cx,
    );
    assert_eq!(handled, Handled::Yes);
}

#[test]
fn tokens_resolve_against_ui_sidebar_fallbacks_without_missing() {
    let (_, reg, theme) = setup();
    assert!(theme.missing(&reg.tokens).is_empty());
    assert_eq!(theme.color("sidebar.bg"), theme.color("ui.sidebar.bg"));
    assert_eq!(theme.color("sidebar.fg"), theme.color("ui.sidebar.fg"));
}

#[test]
fn renders_focused_highlight_type_badge_and_truncates_long_titles() {
    let (mut comp, _, theme) = setup();
    let metrics = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(8.0, 8.0, 200.0, 300.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [
                {
                    "active": true,
                    "title": "Very Long Focused Tab Title That Overflows",
                    "panes": [
                        {
                            "slot": 1,
                            "kind": "shell",
                            "title": "Very Long Focused Pane Title That Overflows",
                            "focused": true
                        },
                        {
                            "slot": 2,
                            "kind": "shell",
                            "title": "idle pane",
                            "focused": false
                        }
                    ]
                }
            ],
            "zones": [{ "name": "sidebar", "visible": true }]
        }),
    );

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);
    assert!(!comp.damaged());
    assert_scene_within(&scene, area, metrics);

    assert!(scene.prims.iter().any(|p| {
        matches!(p, Prim::Rect { fill, .. } if *fill == theme.color("ui.tab.active"))
    }));
    assert!(scene.prims.iter().any(|p| {
        matches!(p, Prim::Text { style, .. } if style.color == theme.color("ui.tab.active_fg"))
    }));
    assert!(
        scene
            .prims
            .iter()
            .any(|p| { matches!(p, Prim::Text { text, .. } if text == "shell") })
    );
    assert!(
        scene
            .prims
            .iter()
            .any(|p| { matches!(p, Prim::Text { text, .. } if text.ends_with('…')) })
    );
}

#[test]
fn clicking_pane_emits_focus_and_tab_select_only_for_other_tabs() {
    let (mut comp, _, theme) = setup();
    let area = Rect::new(8.0, 8.0, 220.0, 300.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [
                {
                    "active": true,
                    "title": "first",
                    "panes": [
                        { "slot": 10, "kind": "shell", "title": "main", "focused": true }
                    ]
                },
                {
                    "active": false,
                    "title": "second",
                    "panes": [
                        { "slot": 21, "kind": "shell", "title": "logs", "focused": false }
                    ]
                }
            ],
            "zones": []
        }),
    );

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);

    let text_pos = |needle: &str| {
        scene
            .prims
            .iter()
            .find_map(|p| match p {
                Prim::Text { pos, text, .. } if text == needle => {
                    Some(Point::new(pos.x - area.x + 4.0, pos.y - area.y + 4.0))
                }
                _ => None,
            })
            .unwrap()
    };

    assert_eq!(
        click_at(comp.as_mut(), text_pos("main")),
        vec![Command::parse("pane.focus 10").unwrap()]
    );
    assert_eq!(
        click_at(comp.as_mut(), text_pos("logs")),
        vec![
            Command::parse("tab.select 2").unwrap(),
            Command::parse("pane.focus 21").unwrap(),
        ]
    );
}

#[test]
fn hundred_panes_scroll_with_wheel_and_click_hits_scrolled_item() {
    let (mut comp, _, theme) = setup();
    let metrics = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 240.0, 220.0);
    let panes: Vec<Value> = (1..=100)
        .map(|i| {
            json!({
                "slot": i,
                "kind": "shell",
                "title": format!("pane-{i:03}"),
                "focused": i == 1,
            })
        })
        .collect();
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [{ "active": true, "title": "many", "panes": panes }],
            "zones": []
        }),
    );

    let mut top_scene = Scene::default();
    comp.draw(area, &mut top_scene, &theme);
    assert_scene_within(&top_scene, area, metrics);
    assert!(
        top_scene
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "pane-001"))
    );
    assert!(
        !top_scene
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "pane-100"))
    );

    wheel(comp.as_mut(), -95.0);
    assert!(comp.damaged());

    let mut bottom_scene = Scene::default();
    comp.draw(area, &mut bottom_scene, &theme);
    assert_scene_within(&bottom_scene, area, metrics);
    assert!(
        !bottom_scene
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "pane-001"))
    );
    let pos_100 = bottom_scene
        .prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { pos, text, .. } if text == "pane-100" => {
                Some(Point::new(pos.x + 4.0, pos.y + 4.0))
            }
            _ => None,
        })
        .expect("pane-100 visible after scrolling down");
    assert_eq!(
        click_at(comp.as_mut(), pos_100),
        vec![Command::parse("pane.focus 100").unwrap()]
    );

    wheel(comp.as_mut(), 500.0);
    let mut back_scene = Scene::default();
    comp.draw(area, &mut back_scene, &theme);
    assert!(
        back_scene
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "pane-001"))
    );
}

#[test]
fn identical_layout_changed_keeps_damaged_false_after_draw() {
    let (mut comp, _, theme) = setup();
    let payload = json!({
        "tabs": [
            {
                "active": true,
                "title": "main",
                "panes": [
                    { "slot": 1, "kind": "shell", "title": "zsh", "focused": true }
                ]
            }
        ],
        "zones": [{ "name": "sidebar", "visible": true }]
    });
    send_layout(comp.as_mut(), payload.clone());

    let mut scene = Scene::default();
    comp.draw(Rect::new(0.0, 0.0, 220.0, 200.0), &mut scene, &theme);
    assert!(!comp.damaged());

    send_layout(comp.as_mut(), payload);
    assert!(!comp.damaged());
}

#[test]
fn clicking_inactive_tab_header_emits_tab_select() {
    let (mut comp, _, theme) = setup();
    let area = Rect::new(8.0, 8.0, 220.0, 300.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [
                {
                    "active": true,
                    "title": "first",
                    "panes": [
                        { "slot": 10, "kind": "shell", "title": "main", "focused": true }
                    ]
                },
                {
                    "active": false,
                    "title": "second",
                    "panes": [
                        { "slot": 21, "kind": "shell", "title": "logs", "focused": false }
                    ]
                }
            ],
            "zones": []
        }),
    );

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);

    let pos_second = scene
        .prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { pos, text, .. } if text == "2 · second" => {
                Some(Point::new(pos.x - area.x + 4.0, pos.y - area.y + 4.0))
            }
            _ => None,
        })
        .expect("inactive tab header visible");

    assert_eq!(
        click_at(comp.as_mut(), pos_second),
        vec![Command::parse("tab.select 2").unwrap()]
    );
}

fn send_agents(comp: &mut dyn Component, payload: Value) {
    let mut cx = Ctx::new(Some(SlotId(9)), false, Waker::new(|| {}));
    let handled = comp.on_event(
        &Event::Bus(BusEvent {
            name: "agents.state".into(),
            payload,
        }),
        &mut cx,
    );
    assert_eq!(handled, Handled::Yes);
}

#[test]
fn agents_state_draws_state_colors_waiting_first_in_queue_order_and_clicks_focus() {
    let (mut comp, _, theme) = setup();
    let metrics = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 260.0, 520.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [
                {
                    "active": true,
                    "title": "work",
                    "panes": [
                        { "slot": 1, "kind": "shell", "title": "zsh", "focused": true },
                        { "slot": 2, "kind": "shell", "title": "codex", "focused": false }
                    ]
                },
                {
                    "active": false,
                    "title": "review",
                    "panes": [
                        { "slot": 3, "kind": "shell", "title": "agy", "focused": false },
                        { "slot": 4, "kind": "shell", "title": "claude", "focused": false }
                    ]
                }
            ],
            "zones": []
        }),
    );
    send_agents(
        comp.as_mut(),
        json!({
            "panes": {
                "1": { "agent": "claude", "account": "main", "model": "opus", "context_pct": 42, "branch": "main", "state": "working", "since": 100 },
                "2": { "agent": "codex", "model": "gpt-5", "context_pct": 55, "branch": "feat/b", "state": "waiting", "since": 200 },
                "3": { "agent": "agy", "state": "error", "since": 300 },
                "4": { "agent": "claude", "account": "work", "model": "sonnet", "context_pct": 70, "branch": "fix/a", "state": "waiting", "since": 150 }
            },
            "waiting": [4, 2]
        }),
    );

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);
    assert!(!comp.damaged());
    assert_scene_within(&scene, area, metrics);

    let y_of = |needle: &str| {
        scene
            .prims
            .iter()
            .find_map(|p| match p {
                Prim::Text { pos, text, .. } if text == needle => Some(pos.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text {needle:?}"))
    };
    let color_of = |needle: &str| {
        scene
            .prims
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, style, .. } if text == needle => Some(style.color),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text {needle:?}"))
    };

    let y_first_waiting = y_of("claude · work");
    let y_second_waiting = y_of("codex");
    let y_working = y_of("claude · main");
    let y_error = y_of("agy");
    assert!(y_first_waiting < y_second_waiting);
    assert!(y_second_waiting < y_working);
    assert!(y_working < y_error);

    assert_eq!(color_of("waiting"), theme.color("agents.state.waiting"));
    assert_eq!(color_of("working"), theme.color("agents.state.working"));
    assert_eq!(color_of("error"), theme.color("agents.state.error"));
    assert!(
        scene
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "70%"))
    );

    let pos_waiting_tab2 = scene
        .prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { pos, text, .. } if text == "claude · work" => {
                Some(Point::new(pos.x + 4.0, pos.y + 4.0))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        click_at(comp.as_mut(), pos_waiting_tab2),
        vec![
            Command::parse("tab.select 2").unwrap(),
            Command::parse("pane.focus 4").unwrap(),
        ]
    );
}

#[test]
fn agents_state_omits_missing_fields_truncates_long_labels_and_skips_no_op_damage() {
    let (mut comp, _, theme) = setup();
    let metrics = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 220.0, 320.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [{
                "active": true,
                "title": "main",
                "panes": [
                    { "slot": 1, "kind": "shell", "title": "done-shell", "focused": false },
                    { "slot": 2, "kind": "shell", "title": "long-shell", "focused": true }
                ]
            }],
            "zones": []
        }),
    );
    let agents_payload = json!({
        "panes": {
            "1": { "state": "done", "since": 10 },
            "2": {
                "agent": "claude",
                "model": "claude-opus-4-1-20260101-extended-name",
                "branch": "feature/very-long-branch-name-for-truncation-check",
                "state": "working",
                "since": 20
            }
        },
        "waiting": []
    });
    send_agents(comp.as_mut(), agents_payload.clone());

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);
    assert!(!comp.damaged());
    assert_scene_within(&scene, area, metrics);

    let texts: Vec<&str> = scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"done"));
    assert!(scene.prims.iter().any(|p| {
        matches!(p, Prim::Text { text, style, .. } if text == "done" && style.color == theme.color("agents.state.done"))
    }));
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("undefined") || t.contains("null") || t.contains('%'))
    );
    assert!(texts.iter().filter(|t| t.ends_with('…')).count() >= 2);

    send_agents(comp.as_mut(), agents_payload);
    assert!(!comp.damaged());
}

#[test]
fn agents_state_follows_waiting_order_against_since_and_discards_out_of_range_context_pct() {
    let (mut comp, _, theme) = setup();
    let area = Rect::new(0.0, 0.0, 260.0, 520.0);
    send_layout(
        comp.as_mut(),
        json!({
            "tabs": [
                {
                    "active": true,
                    "title": "work",
                    "panes": [
                        { "slot": 1, "kind": "shell", "title": "zsh", "focused": true },
                        { "slot": 2, "kind": "shell", "title": "codex", "focused": false },
                        { "slot": 3, "kind": "shell", "title": "agy", "focused": false },
                        { "slot": 4, "kind": "shell", "title": "claude", "focused": false }
                    ]
                }
            ],
            "zones": []
        }),
    );
    send_agents(
        comp.as_mut(),
        json!({
            "panes": {
                "1": { "agent": "claude", "context_pct": 150, "state": "working", "since": 100 },
                "2": { "agent": "codex", "context_pct": 0, "state": "waiting", "since": 200 },
                "3": { "agent": "agy", "context_pct": -5, "state": "done", "since": 300 },
                "4": { "agent": "claude", "account": "work", "context_pct": 100, "state": "waiting", "since": 150 },
                "5": { "agent": "codex", "state": "waiting", "since": 50 }
            },
            "waiting": [5, 2, 4, 2]
        }),
    );

    let mut scene = Scene::default();
    comp.draw(area, &mut scene, &theme);

    let texts: Vec<&str> = scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"Waiting (2)"));
    assert!(!texts.contains(&"150%"));
    assert!(!texts.contains(&"-5%"));
    assert!(texts.contains(&"0%"));
    assert!(texts.contains(&"100%"));

    let y_of = |needle: &str| {
        scene
            .prims
            .iter()
            .find_map(|p| match p {
                Prim::Text { pos, text, .. } if text == needle => Some(pos.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text {needle:?}"))
    };
    assert!(y_of("codex") < y_of("claude · work"));

    let track_color = theme.color("widget.bar.track");
    let waiting_color = theme.color("agents.state.waiting");
    let tracks: Vec<Rect> = scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { rect, fill, .. }
                if (rect.h - 3.0).abs() < 0.01 && *fill == track_color =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .collect();
    let fills: Vec<Rect> = scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { rect, fill, .. }
                if (rect.h - 3.0).abs() < 0.01 && *fill == waiting_color =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(tracks.len(), 2);
    assert_eq!(fills.len(), 1);
    assert!((fills[0].w - tracks[1].w).abs() < 0.01);
}
