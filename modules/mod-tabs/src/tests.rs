use serde_json::json;
use term_core::{
    BusEvent, Color, Ctx, Effect, Event, Handled, MouseButton, MouseEvent, MouseKind, Point, Prim,
    Rect, Scene, Theme, ThemeValue, Waker,
};

use super::*;

fn theme() -> Theme {
    Theme::new(
        HashMap::from([
            (
                "tabs.active".into(),
                ThemeValue::Color(Color::rgb8(34, 51, 68)),
            ),
            (
                "tabs.idle".into(),
                ThemeValue::Color(Color::rgb8(17, 17, 17)),
            ),
            (
                "tabs.fg".into(),
                ThemeValue::Color(Color::rgb8(238, 238, 238)),
            ),
            (
                "ui.tab.active_fg".into(),
                ThemeValue::Color(Color::rgb8(255, 255, 255)),
            ),
            (
                "ui.border.idle".into(),
                ThemeValue::Color(Color::rgb8(51, 51, 51)),
            ),
            (
                "ui.border.focus".into(),
                ThemeValue::Color(Color::rgb8(85, 85, 85)),
            ),
        ]),
        TABS_TOKENS,
    )
}

fn component(hide_single: bool) -> TabStrip {
    TabStrip {
        hide_single,
        metrics: TextMetrics::new(8.0, 16.0),
        ..TabStrip::default()
    }
}

fn layout_event(tabs: usize, active: usize) -> Event {
    Event::Bus(BusEvent {
        name: "layout.changed".into(),
        payload: json!({
            "tabs": (0..tabs).map(|i| json!({
                "active": i == active,
                "title": format!("Long editor title {i}"),
                "panes": [{"slot": i + 1, "kind": "shell", "focused": true}]
            })).collect::<Vec<_>>(),
            "zones": []
        }),
    })
}

fn mouse(pos: Point, button: MouseButton) -> Event {
    Event::Mouse(MouseEvent {
        pos,
        kind: MouseKind::Down(button),
        mods: term_core::Mods::NONE,
    })
}

fn run_event(component: &mut TabStrip, event: Event) -> Vec<Effect> {
    let mut cx = Ctx::new(Some(term_core::SlotId(1)), true, Waker::new(|| {}));
    assert_eq!(component.on_event(&event, &mut cx), Handled::Yes);
    cx.take_effects()
}

#[test]
fn draws_one_three_and_twenty_tabs_and_hides_single_when_configured() {
    let mut component = component(false);
    let theme = theme();
    for (count, width) in [(1, 320.0), (3, 500.0), (20, 700.0)] {
        run_event(&mut component, layout_event(count, count.saturating_sub(1)));
        assert!(component.damaged());
        let area = Rect::new(20.0, 4.0, width, 28.0);
        let mut scene = Scene::default();
        component.draw(area, &mut scene, &theme);
        assert_eq!(component.hits.len(), count + 1);
        assert!(!component.damaged());
        assert!(
            scene
                .prims
                .iter()
                .any(|prim| matches!(prim, Prim::Text { text, .. } if text.contains('×')))
        );
        if count == 3 {
            let fills: Vec<_> = scene
                .prims
                .iter()
                .filter_map(|prim| match prim {
                    Prim::Rect { fill, .. } => Some(*fill),
                    _ => None,
                })
                .collect();
            assert_eq!(fills[2], theme.color("tabs.active"));
            assert_eq!(fills[0], theme.color("tabs.idle"));
            assert!(scene.prims.iter().any(|prim| {
                matches!(prim, Prim::Text { text, style, .. } if text.starts_with("Long editor") && style.color == theme.color("tabs.fg") && style.color != theme.color("tabs.active"))
            }));
        }
        if count == 20 {
            assert!(
                scene
                    .prims
                    .iter()
                    .any(|prim| matches!(prim, Prim::Text { text, .. } if text.contains('…')))
            );
        }
    }
    let mut module = TabsModule;
    let mut cx = Ctx::new(None, false, Waker::new(|| {}));
    let mut hidden = module
        .create(
            "tabs",
            &json!({"hide_single": true, "cell_width": 9.0, "cell_height": 18.0}),
            &mut cx,
        )
        .unwrap();
    hidden.on_event(
        &layout_event(1, 0),
        &mut Ctx::new(None, false, Waker::new(|| {})),
    );
    let mut scene = Scene::default();
    hidden.draw(Rect::new(0.0, 0.0, 300.0, 28.0), &mut scene, &theme);
    assert!(scene.prims.is_empty());
}

#[test]
fn clicks_select_close_and_create_tabs() {
    let mut component = component(false);
    run_event(
        &mut component,
        Event::Bus(BusEvent {
            name: "layout.changed".into(),
            payload: json!({"tabs": [
                {"active": true, "title": "A", "panes": []},
                {"active": false, "title": "B", "panes": []},
                {"active": false, "title": "C", "panes": []}
            ]}),
        }),
    );
    let mut scene = Scene::default();
    component.draw(Rect::new(100.0, 20.0, 500.0, 28.0), &mut scene, &theme());

    let hit = component.hits[1];
    let middle = run_event(
        &mut component,
        mouse(
            Point::new(hit.rect.x + hit.rect.w / 2.0, hit.rect.y + hit.rect.h / 2.0),
            MouseButton::Middle,
        ),
    );
    assert!(
        matches!(&middle[..], [Effect::Run(select), Effect::Run(close)] if select.name == "tab.select" && select.args == ["2"] && close.name == "pane.close")
    );

    let hit = component.hits[0];
    let select_only = run_event(
        &mut component,
        mouse(
            Point::new(hit.rect.x + hit.rect.w / 2.0, hit.rect.y + hit.rect.h / 2.0),
            MouseButton::Left,
        ),
    );
    assert!(matches!(&select_only[..], [Effect::Run(select)] if select.args == ["1"]));

    let close = run_event(
        &mut component,
        mouse(
            Point::new(
                hit.close_x + hit.close_width / 2.0,
                hit.rect.y + hit.rect.h / 2.0,
            ),
            MouseButton::Left,
        ),
    );
    assert!(
        matches!(&close[..], [Effect::Run(select), Effect::Run(close)] if select.args == ["1"] && close.name == "pane.close")
    );

    let hit = component.hits[2];
    let select = run_event(
        &mut component,
        mouse(
            Point::new(hit.rect.x + hit.rect.w / 2.0, hit.rect.y + hit.rect.h / 2.0),
            MouseButton::Left,
        ),
    );
    assert!(
        matches!(&select[..], [Effect::Run(command)] if command.name == "tab.select" && command.args == ["3"])
    );

    let hit = *component.hits.last().unwrap();
    let new = run_event(
        &mut component,
        mouse(
            Point::new(hit.rect.x + hit.rect.w / 2.0, hit.rect.y + hit.rect.h / 2.0),
            MouseButton::Left,
        ),
    );
    assert!(matches!(&new[..], [Effect::Run(command)] if command.name == "tab.new"));
}

#[test]
fn empty_titles_fall_back_to_focused_kind_and_tab_number() {
    let tabs = parse_tabs(&json!({"tabs": [
        {"title": "", "active": true, "panes": [{"focused": true, "title": "", "kind": "shell"}]},
        {"title": "", "active": false, "panes": [{"focused": true, "title": "", "kind": ""}]}
    ]}));
    assert_eq!(tabs[0].title, "shell");
    assert_eq!(tabs[1].title, "Tab 2");
}

#[test]
fn unchanged_layout_event_does_not_mark_component_damaged() {
    let mut component = component(false);
    let event = layout_event(2, 0);
    run_event(&mut component, event.clone());
    let mut scene = Scene::default();
    component.draw(Rect::new(0.0, 0.0, 400.0, 28.0), &mut scene, &theme());
    assert!(!component.damaged());
    run_event(&mut component, event);
    assert!(!component.damaged());
}
