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
                ThemeValue::Color(Color::from_hex("#223344").unwrap()),
            ),
            (
                "tabs.idle".into(),
                ThemeValue::Color(Color::from_hex("#111111").unwrap()),
            ),
            (
                "tabs.fg".into(),
                ThemeValue::Color(Color::from_hex("#eeeeee").unwrap()),
            ),
            (
                "ui.tab.active_fg".into(),
                ThemeValue::Color(Color::from_hex("#ffffff").unwrap()),
            ),
            (
                "ui.border.idle".into(),
                ThemeValue::Color(Color::from_hex("#333333").unwrap()),
            ),
            (
                "ui.border.focus".into(),
                ThemeValue::Color(Color::from_hex("#555555").unwrap()),
            ),
        ]),
        TABS_TOKENS,
    )
}

fn component(hide_single: bool) -> TabStrip {
    TabStrip {
        hide_single,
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
        .create("tabs", &json!({"hide_single": true}), &mut cx)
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
    run_event(&mut component, layout_event(3, 0));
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
    let close = run_event(
        &mut component,
        mouse(
            Point::new(hit.close_x + 1.0, hit.rect.y + hit.rect.h / 2.0),
            MouseButton::Left,
        ),
    );
    assert!(
        matches!(&close[..], [Effect::Run(select), Effect::Run(close)] if select.args == ["1"] && close.name == "pane.close")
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
