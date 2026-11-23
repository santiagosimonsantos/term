use std::collections::HashMap;

use term_core::{Color, Prim, Rect, Registry, Scene, Theme, ThemeValue};
use term_widgets::{
    Badge, BarItem, BigNumber, Button, Card, Heatmap, ListItem, SelectList, Sparkline, TOKENS,
    Table, TextMetrics, draw_badge, draw_bars, draw_big_number, draw_button, draw_card,
    draw_heatmap, draw_list, draw_sparkline, draw_tab_strip, draw_table, register_tokens,
};

fn empty_theme() -> Theme {
    Theme::new(HashMap::new(), TOKENS)
}

fn populated_theme() -> Theme {
    let vals = HashMap::from([
        ("ui.bg".into(), ThemeValue::Color(Color::rgb8(16, 16, 18))),
        (
            "ui.fg".into(),
            ThemeValue::Color(Color::rgb8(214, 214, 214)),
        ),
        (
            "ui.surface".into(),
            ThemeValue::Color(Color::rgb8(22, 22, 26)),
        ),
        (
            "ui.muted".into(),
            ThemeValue::Color(Color::rgb8(122, 127, 138)),
        ),
        (
            "ui.accent".into(),
            ThemeValue::Color(Color::rgb8(245, 169, 127)),
        ),
        (
            "ui.border.idle".into(),
            ThemeValue::Color(Color::rgb8(42, 42, 48)),
        ),
        (
            "ui.border.focus".into(),
            ThemeValue::Color(Color::rgb8(245, 169, 127)),
        ),
        (
            "ui.tab.active".into(),
            ThemeValue::Color(Color::rgb8(30, 30, 36)),
        ),
        (
            "ui.tab.idle".into(),
            ThemeValue::Color(Color::rgb8(20, 20, 23)),
        ),
        (
            "ui.tab.fg".into(),
            ThemeValue::Color(Color::rgb8(122, 127, 138)),
        ),
        (
            "ui.tab.active_fg".into(),
            ThemeValue::Color(Color::rgb8(214, 214, 214)),
        ),
        (
            "agents.state.working".into(),
            ThemeValue::Color(Color::rgb8(97, 175, 239)),
        ),
    ]);
    Theme::new(vals, TOKENS)
}

fn assert_scene_within(scene: &Scene, area: Rect, allow_text_oversize: bool, metrics: TextMetrics) {
    assert!(!scene.prims.is_empty());
    let eps = 0.01;
    for prim in &scene.prims {
        match prim {
            Prim::Rect { rect, .. } => {
                assert!(rect.x >= area.x - eps, "rect.x {} < {}", rect.x, area.x);
                assert!(rect.y >= area.y - eps, "rect.y {} < {}", rect.y, area.y);
                assert!(
                    rect.x + rect.w <= area.x + area.w + eps,
                    "rect right {} > {}",
                    rect.x + rect.w,
                    area.x + area.w
                );
                assert!(
                    rect.y + rect.h <= area.y + area.h + eps,
                    "rect bottom {} > {}",
                    rect.y + rect.h,
                    area.y + area.h
                );
            }
            Prim::Line { from, to, .. } => {
                assert!(from.x >= area.x - eps && from.x <= area.x + area.w + eps);
                assert!(to.x >= area.x - eps && to.x <= area.x + area.w + eps);
                assert!(from.y >= area.y - eps && from.y <= area.y + area.h + eps);
                assert!(to.y >= area.y - eps && to.y <= area.y + area.h + eps);
            }
            Prim::Text { pos, text, style } => {
                assert!(pos.x >= area.x - eps && pos.x <= area.x + area.w + eps);
                assert!(pos.y >= area.y - eps && pos.y <= area.y + area.h + eps);
                if !allow_text_oversize {
                    let cw = metrics.cell_width * (style.size / metrics.font_size());
                    let tw = text.chars().count() as f32 * cw;
                    assert!(
                        pos.x + tw <= area.x + area.w + eps,
                        "text {:?} width {tw} overflows area {:?}",
                        text,
                        area
                    );
                }
            }
            _ => {}
        }
    }
}

fn assert_all_colors_transparent(scene: &Scene) {
    for prim in &scene.prims {
        match prim {
            Prim::Rect { fill, border, .. } => {
                assert_eq!(*fill, Color::TRANSPARENT);
                if let Some(b) = border {
                    assert_eq!(b.color, Color::TRANSPARENT);
                }
            }
            Prim::Line { color, .. } => assert_eq!(*color, Color::TRANSPARENT),
            Prim::Text { style, .. } => assert_eq!(style.color, Color::TRANSPARENT),
            _ => {}
        }
    }
}

#[test]
fn tokens_register_and_resolve_without_missing() {
    let mut reg = Registry::default();
    let mut m = reg.for_module(0, "widgets");
    register_tokens(&mut m);
    assert_eq!(reg.tokens.len(), TOKENS.len());

    let theme = populated_theme();
    assert!(theme.missing(TOKENS).is_empty());
}

#[test]
fn card_truncates_title_stays_in_rect_and_uses_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(10.0, 20.0, 120.0, 80.0);
    let card = Card {
        title: Some("Very Long Card Header Title"),
        ..Card::default()
    };

    let mut s_empty = Scene::default();
    let inner = draw_card(&mut s_empty, area, &empty_theme(), m, &card);
    assert!(inner.x >= area.x && inner.y > area.y);
    assert!(inner.x + inner.w <= area.x + area.w);
    assert!(inner.y + inner.h <= area.y + area.h);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_card(&mut s_full, area, &populated_theme(), m, &card);
    assert!(matches!(s_full.prims[0], Prim::Rect { fill, .. } if fill != Color::TRANSPARENT));
}

#[test]
fn big_number_truncates_and_respects_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 110.0, 72.0);
    let stat = BigNumber {
        value: "1234567890",
        label: Some("Tokens this week"),
        delta: Some("+42.5%"),
        accent: true,
    };

    let mut s_empty = Scene::default();
    draw_big_number(&mut s_empty, area, &empty_theme(), m, &stat);
    assert_scene_within(&s_empty, area, true, m);
    assert_all_colors_transparent(&s_empty);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_big_number(&mut s_full, area, &populated_theme(), m, &stat);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { style, .. } if style.color != Color::TRANSPARENT))
    );
}

#[test]
fn sparkline_handles_series_and_empty_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(5.0, 5.0, 140.0, 40.0);
    let spark = Sparkline {
        values: &[1.0, 4.0, 2.0, 8.0, 5.0],
        line_width: 2.0,
        token: None,
    };

    let mut s_empty = Scene::default();
    draw_sparkline(&mut s_empty, area, &empty_theme(), &spark);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    let line_count = s_empty
        .prims
        .iter()
        .filter(|p| matches!(p, Prim::Line { .. }))
        .count();
    assert_eq!(line_count, 4);

    let mut s_full = Scene::default();
    draw_sparkline(&mut s_full, area, &populated_theme(), &spark);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Line { color, .. } if *color != Color::TRANSPARENT))
    );
}

#[test]
fn bars_clamp_ratios_truncate_labels_and_stay_in_rect() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(10.0, 10.0, 100.0, 64.0);
    let bars = [
        BarItem {
            label: "Very Long Account Name",
            value: 150.0,
            max: 100.0,
            token: None,
        },
        BarItem {
            label: "Codex",
            value: 40.0,
            max: 100.0,
            token: None,
        },
    ];

    let mut s_empty = Scene::default();
    draw_bars(&mut s_empty, area, &empty_theme(), m, &bars);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_bars(&mut s_full, area, &populated_theme(), m, &bars);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill != Color::TRANSPARENT))
    );
}

#[test]
fn heatmap_draws_grid_within_rect_and_uses_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(20.0, 30.0, 120.0, 60.0);
    let values = [0.0, 0.2, 0.5, 0.9, 0.1, 0.6];
    let map = Heatmap {
        cols: 3,
        rows: 2,
        values: &values,
        gap: 4.0,
    };

    let mut s_empty = Scene::default();
    draw_heatmap(&mut s_empty, area, &empty_theme(), &map);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert_eq!(s_empty.prims.len(), 6);

    let mut s_full = Scene::default();
    draw_heatmap(&mut s_full, area, &populated_theme(), &map);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill != Color::TRANSPARENT))
    );
}

#[test]
fn table_truncates_cells_returns_hits_and_stays_in_rect() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 160.0, 80.0);
    let r0 = ["LongModelName", "1234567890"];
    let r1 = ["Sonnet", "99%"];
    let r2 = ["HiddenRow", "0%"];
    let rows: [&[&str]; 3] = [&r0, &r1, &r2];
    let table = Table {
        headers: &["Model", "Usage"],
        rows: &rows,
        weights: &[2.0, 1.0],
    };

    let mut s_empty = Scene::default();
    let hits = draw_table(&mut s_empty, area, &empty_theme(), m, &table);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].1, 0);
    assert_eq!(hits[1].1, 1);
    assert!(hits[0].0.y + hits[0].0.h <= hits[1].0.y);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_table(&mut s_full, area, &populated_theme(), m, &table);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { style, .. } if style.color != Color::TRANSPARENT))
    );
}

#[test]
fn select_list_returns_hits_truncates_and_respects_empty_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(4.0, 4.0, 180.0, 90.0);
    let items = [
        ListItem {
            label: "First Very Long Pane Title",
            detail: Some("~/dev/very-long-workspace-path"),
            badge: Some("working"),
        },
        ListItem {
            label: "Second",
            detail: Some("~/dev/app"),
            badge: None,
        },
        ListItem {
            label: "Third",
            detail: Some("~/dev/extra"),
            badge: None,
        },
    ];
    let list = SelectList {
        items: &items,
        selected: Some(0),
        scroll: 0,
    };

    let mut s_empty = Scene::default();
    let hits = draw_list(&mut s_empty, area, &empty_theme(), m, &list);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].1, 0);
    assert_eq!(hits[1].1, 1);
    assert!(hits[0].0.y + hits[0].0.h <= hits[1].0.y);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_list(&mut s_full, area, &populated_theme(), m, &list);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill != Color::TRANSPARENT))
    );
}

#[test]
fn button_and_tab_strip_return_hits_truncate_and_use_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let btn_area = Rect::new(10.0, 10.0, 80.0, 28.0);
    let mut s_btn = Scene::default();
    let hit = draw_button(
        &mut s_btn,
        btn_area,
        &empty_theme(),
        m,
        &Button {
            label: "Long Button Label",
            active: true,
            focused: true,
        },
    );
    assert_eq!(hit, btn_area);
    assert_scene_within(&s_btn, btn_area, false, m);
    assert_all_colors_transparent(&s_btn);
    assert!(
        s_btn
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let strip_area = Rect::new(0.0, 0.0, 160.0, 28.0);
    let tabs = [
        Button {
            label: "Shell One",
            active: true,
            focused: false,
        },
        Button {
            label: "Shell Two",
            active: false,
            focused: false,
        },
    ];
    let mut s_tabs = Scene::default();
    let hits = draw_tab_strip(&mut s_tabs, strip_area, &populated_theme(), m, &tabs, 4.0);
    assert_eq!(hits.len(), 2);
    assert!(hits[0].0.x + hits[0].0.w < hits[1].0.x);
    assert_scene_within(&s_tabs, strip_area, false, m);
}

#[test]
fn badge_truncates_returns_hit_rect_and_uses_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(12.0, 12.0, 64.0, 24.0);
    let badge = Badge {
        text: "waiting-input",
        bg_token: None,
        fg_token: None,
    };

    let mut s_empty = Scene::default();
    let rect = draw_badge(&mut s_empty, area, &empty_theme(), m, &badge);
    assert!(rect.w <= area.w && rect.h <= area.h);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let mut s_full = Scene::default();
    draw_badge(&mut s_full, area, &populated_theme(), m, &badge);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill != Color::TRANSPARENT))
    );
}
