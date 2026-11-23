use std::collections::HashMap;

use term_core::{Color, Prim, Rect, Registry, Scene, Theme, ThemeValue};
use term_widgets::{
    Badge, BarItem, BiDirBars, BigNumber, Button, Card, Heatmap, ListItem, MiniBars, SelectList,
    Sparkline, StackedSegment, TOKENS, Table, TextMetrics, draw_badge, draw_bars, draw_bidir_bars,
    draw_big_number, draw_button, draw_card, draw_heatmap, draw_list, draw_mini_bars,
    draw_sparkline, draw_stacked_bar, draw_tab_strip, draw_table, register_tokens,
    truncate_ellipsis,
};

fn empty_theme() -> Theme {
    Theme::new(HashMap::new(), TOKENS)
}

fn c(r: u8, g: u8, b: u8) -> Color {
    Color::rgb8(r, g, b)
}

fn populated_theme() -> Theme {
    let entries: &[(&str, Color)] = &[
        ("ui.bg", c(16, 16, 18)),
        ("ui.fg", c(214, 214, 214)),
        ("ui.surface", c(22, 22, 26)),
        ("ui.muted", c(122, 127, 138)),
        ("ui.accent", c(245, 169, 127)),
        ("ui.border.idle", c(42, 42, 48)),
        ("ui.border.focus", c(245, 169, 127)),
        ("ui.tab.active", c(30, 30, 36)),
        ("ui.tab.idle", c(20, 20, 23)),
        ("ui.tab.fg", c(122, 127, 138)),
        ("ui.tab.active_fg", c(220, 225, 230)),
        ("agents.state.working", c(97, 175, 239)),
    ];
    let map = entries
        .iter()
        .map(|&(k, col)| (k.to_string(), ThemeValue::Color(col)))
        .collect();
    Theme::new(map, TOKENS)
}

fn assert_scene_within(scene: &Scene, area: Rect, allow_text_oversize: bool, metrics: TextMetrics) {
    assert!(!scene.prims.is_empty());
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
                let th = metrics.cell_height * scale;
                assert!(pos.x >= area.x - eps && pos.x <= area.x + area.w + eps);
                assert!(pos.y >= area.y - eps && pos.y + th <= area.y + area.h + eps);
                if !allow_text_oversize {
                    let cw = metrics.cell_width * scale;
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
fn truncate_ellipsis_handles_zero_one_and_exact_boundary() {
    assert_eq!(truncate_ellipsis("abcd", 0.0, 8.0), "");
    assert_eq!(truncate_ellipsis("abcd", 7.9, 8.0), "");
    assert_eq!(truncate_ellipsis("abcd", 8.0, 8.0), "…");
    assert_eq!(truncate_ellipsis("abcd", 24.0, 8.0), "ab…");
    assert_eq!(truncate_ellipsis("abcd", 31.9, 8.0), "ab…");
    assert_eq!(truncate_ellipsis("abcd", 32.0, 8.0), "abcd");
}

#[test]
fn card_truncates_title_stays_in_rect_and_uses_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(10.0, 20.0, 120.0, 80.0);
    let card = Card {
        title: Some("Very Long Card Header Title"),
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

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_card(&mut s_full, area, &theme, m, &card);
    assert!(matches!(
        &s_full.prims[0],
        Prim::Rect { fill, border: Some(b), .. }
            if *fill == theme.color("ui.surface") && b.color == theme.color("ui.border.idle")
    ));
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

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_big_number(&mut s_full, area, &theme, m, &stat);
    assert!(matches!(
        &s_full.prims[0],
        Prim::Text { style, .. } if style.color == theme.color("ui.accent")
    ));

    let mut s_short = Scene::default();
    draw_big_number(
        &mut s_short,
        Rect::new(0.0, 0.0, 110.0, m.cell_height - 1.0),
        &theme,
        m,
        &stat,
    );
    assert!(s_short.prims.is_empty());
}

#[test]
fn sparkline_handles_extreme_and_non_finite_values() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(4.0, 8.0, 120.0, 44.0);
    let spark = Sparkline {
        values: &[f32::NAN, -f32::MAX, 0.0, f32::INFINITY, f32::MAX],
    };

    let mut scene = Scene::default();
    draw_sparkline(&mut scene, area, &populated_theme(), &spark);
    assert_scene_within(&scene, area, false, m);
    let lines: Vec<(f32, f32)> = scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { from, to, .. } => Some((from.y, to.y)),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2);
    for &(y0, y1) in &lines {
        assert!(y0.is_finite() && y1.is_finite());
    }
    let plot = area.inset(2.0);
    assert!((lines[0].0 - (plot.y + plot.h)).abs() < 0.01);
    assert!((lines[0].1 - (plot.y + plot.h * 0.5)).abs() < 0.01);
    assert!((lines[1].1 - plot.y).abs() < 0.01);
}

#[test]
fn sparkline_handles_series_and_empty_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(5.0, 5.0, 140.0, 40.0);
    let spark = Sparkline {
        values: &[1.0, 4.0, 2.0, 8.0, 5.0],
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

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_sparkline(&mut s_full, area, &theme, &spark);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Line { color, .. } if *color == theme.color("ui.accent")))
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
        },
        BarItem {
            label: "Codex",
            value: 40.0,
            max: 100.0,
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

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_bars(&mut s_full, area, &theme, m, &bars);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill == theme.color("ui.accent")))
    );
}

#[test]
fn heatmap_maps_thresholds_and_stays_in_rect() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(20.0, 30.0, 180.0, 60.0);
    let values = [0.0, 0.34, 0.35, 0.69, 0.70, 1.0];
    let map = Heatmap {
        cols: 6,
        rows: 1,
        values: &values,
    };

    let mut s_empty = Scene::default();
    draw_heatmap(&mut s_empty, area, &empty_theme(), &map);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert_eq!(s_empty.prims.len(), 6);

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_heatmap(&mut s_full, area, &theme, &map);
    let fills: Vec<Color> = s_full
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { fill, .. } => Some(*fill),
            _ => None,
        })
        .collect();
    assert_eq!(
        fills,
        vec![
            theme.color("ui.bg"),
            theme.color("ui.border.idle"),
            theme.color("agents.state.working"),
            theme.color("agents.state.working"),
            theme.color("ui.accent"),
            theme.color("ui.accent"),
        ]
    );
}

#[test]
fn table_handles_ragged_rows_truncates_and_returns_hits() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(0.0, 0.0, 180.0, 50.0);
    let r0: &[&str] = &["ShortFirstRow"];
    let r1: &[&str] = &["LongModelName", "99%", "Col3"];
    let r2: &[&str] = &["Hidden", "0%", "X"];
    let rows: &[&[&str]] = &[r0, r1, r2];
    let table = Table {
        headers: &[],
        rows,
        weights: &[],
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
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "Col3"))
    );
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_table(&mut s_full, area, &theme, m, &table);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { style, .. } if style.color == theme.color("ui.fg")))
    );
}

#[test]
fn select_list_scrolls_truncates_and_marks_selected_colors() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(4.0, 4.0, 180.0, 90.0);
    let items = [
        ListItem {
            label: "Scrolled Out",
            detail: Some("~/dev/old"),
            badge: None,
        },
        ListItem {
            label: "First Visible Very Long Title",
            detail: Some("~/dev/very-long-workspace-path"),
            badge: Some("working"),
        },
        ListItem {
            label: "Selected Item",
            detail: Some("~/dev/app"),
            badge: None,
        },
    ];
    let list = SelectList {
        items: &items,
        selected: Some(2),
        scroll: 1,
    };

    let mut s_empty = Scene::default();
    let hits = draw_list(&mut s_empty, area, &empty_theme(), m, &list);
    assert_scene_within(&s_empty, area, false, m);
    assert_all_colors_transparent(&s_empty);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].1, 1);
    assert_eq!(hits[1].1, 2);
    assert!(hits[0].0.y + hits[0].0.h <= hits[1].0.y);
    assert!(
        s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );
    assert!(
        !s_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "Scrolled Out"))
    );

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_list(&mut s_full, area, &theme, m, &list);
    assert!(
        s_full
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill, .. } if *fill == theme.color("ui.tab.active")))
    );
    assert!(s_full.prims.iter().any(
        |p| matches!(p, Prim::Text { style, .. } if style.color == theme.color("ui.tab.active_fg"))
    ));
}

#[test]
fn button_and_tab_strip_distinguish_active_focus_and_empty_theme() {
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

    let strip_area = Rect::new(0.0, 0.0, 140.0, 28.0);
    let tabs = [
        Button {
            label: "Very Long Tab One",
            active: true,
            focused: true,
        },
        Button {
            label: "Very Long Tab Two",
            active: false,
            focused: false,
        },
    ];
    let mut s_tabs_empty = Scene::default();
    let empty_hits = draw_tab_strip(&mut s_tabs_empty, strip_area, &empty_theme(), m, &tabs);
    assert_eq!(empty_hits.len(), 2);
    assert_scene_within(&s_tabs_empty, strip_area, false, m);
    assert_all_colors_transparent(&s_tabs_empty);
    assert!(
        s_tabs_empty
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…')))
    );

    let theme = populated_theme();
    let mut s_tabs = Scene::default();
    let hits = draw_tab_strip(&mut s_tabs, strip_area, &theme, m, &tabs);
    assert_eq!(hits.len(), 2);
    assert!(hits[0].0.x + hits[0].0.w < hits[1].0.x);
    assert_scene_within(&s_tabs, strip_area, false, m);

    let rects: Vec<(Color, Color)> = s_tabs
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect {
                fill,
                border: Some(b),
                ..
            } => Some((*fill, b.color)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rects,
        vec![
            (theme.color("ui.tab.active"), theme.color("ui.border.focus")),
            (theme.color("ui.tab.idle"), theme.color("ui.border.idle")),
        ]
    );
    let texts: Vec<Color> = s_tabs
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { style, .. } => Some(style.color),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![theme.color("ui.tab.active_fg"), theme.color("ui.tab.fg")]
    );
}

#[test]
fn badge_truncates_returns_hit_rect_and_uses_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(12.0, 12.0, 64.0, 24.0);
    let badge = Badge {
        text: "waiting-input",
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

    let theme = populated_theme();
    let mut s_full = Scene::default();
    draw_badge(&mut s_full, area, &theme, m, &badge);
    assert!(matches!(
        &s_full.prims[0],
        Prim::Rect { fill, .. } if *fill == theme.color("ui.surface")
    ));

    let frac = TextMetrics::new(8.4, 16.8);
    let mut s_esc = Scene::default();
    draw_badge(
        &mut s_esc,
        Rect::new(0.0, 0.0, 80.0, 26.0),
        &theme,
        frac,
        &Badge { text: "esc" },
    );
    assert!(
        s_esc
            .prims
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "esc"))
    );
}

#[test]
fn mini_bidir_and_stacked_bars_stay_within_bounds_and_use_theme() {
    let m = TextMetrics::new(8.0, 16.0);
    let area = Rect::new(10.0, 20.0, 120.0, 48.0);
    let theme = populated_theme();

    let mut s_mini_empty = Scene::default();
    draw_mini_bars(
        &mut s_mini_empty,
        area,
        &empty_theme(),
        &MiniBars {
            values: &[1.0, 0.0, f32::NAN, 4.0, 2.0],
            color_token: "chart.output",
        },
    );
    assert_eq!(s_mini_empty.prims.len(), 3);
    assert_scene_within(&s_mini_empty, area, false, m);
    assert_all_colors_transparent(&s_mini_empty);

    let many: Vec<f32> = (1..=200).map(|i| i as f32).collect();
    let mut s_mini_dense = Scene::default();
    draw_mini_bars(
        &mut s_mini_dense,
        Rect::new(0.0, 0.0, 40.0, 24.0),
        &theme,
        &MiniBars {
            values: &many,
            color_token: "chart.input",
        },
    );
    assert_eq!(s_mini_dense.prims.len(), 40);
    assert_scene_within(&s_mini_dense, Rect::new(0.0, 0.0, 40.0, 24.0), false, m);

    let mut s_bidir = Scene::default();
    draw_bidir_bars(
        &mut s_bidir,
        area,
        &theme,
        &BiDirBars {
            up: &[10.0, 0.0, 30.0, 15.0],
            down: &[2.0, 5.0, 0.0, 1.0],
        },
    );
    assert!(matches!(s_bidir.prims[0], Prim::Line { .. }));
    assert_eq!(s_bidir.prims.len(), 1 + 3 + 3);
    assert_scene_within(&s_bidir, area, false, m);
    let fills: Vec<Color> = s_bidir
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { fill, .. } => Some(*fill),
            _ => None,
        })
        .collect();
    assert!(fills.contains(&theme.color("chart.input")));
    assert!(fills.contains(&theme.color("chart.output")));

    let mut s_bidir_empty = Scene::default();
    draw_bidir_bars(
        &mut s_bidir_empty,
        area,
        &empty_theme(),
        &BiDirBars {
            up: &[1.0],
            down: &[1.0],
        },
    );
    assert_all_colors_transparent(&s_bidir_empty);

    let bar_area = Rect::new(4.0, 8.0, 100.0, 8.0);
    let mut s_stack = Scene::default();
    draw_stacked_bar(
        &mut s_stack,
        bar_area,
        &theme,
        &[
            StackedSegment {
                value: 60.0,
                color_token: "chart.input",
            },
            StackedSegment {
                value: 40.0,
                color_token: "chart.output",
            },
        ],
    );
    assert_eq!(s_stack.prims.len(), 2);
    assert_scene_within(&s_stack, bar_area, false, m);

    let mut s_stack_zero = Scene::default();
    draw_stacked_bar(&mut s_stack_zero, bar_area, &theme, &[]);
    assert_eq!(s_stack_zero.prims.len(), 1);
    assert!(matches!(
        &s_stack_zero.prims[0],
        Prim::Rect { fill, .. } if *fill == theme.color("ui.bg")
    ));
}
