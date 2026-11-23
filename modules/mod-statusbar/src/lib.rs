mod clock;

use serde_json::Value;
use term_core::{
    BusEvent, Command, Component, Ctx, Effect, Event, Handled, Module, ModuleRegistry, Point, Rect,
    Scene, TextStyle, Theme, Waker, Weight,
};
use term_widgets::{TextMetrics, truncate_ellipsis};

use clock::ClockHandle;

const DEFAULT_CELL_W: f32 = 8.0;
const DEFAULT_CELL_H: f32 = 16.0;

#[derive(Default)]
pub struct StatusbarModule;

impl Module for StatusbarModule {
    fn name(&self) -> &'static str {
        "statusbar"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("statusbar");
        reg.subscribe("layout.changed");
        reg.subscribe("app.sync");
        reg.token("statusbar.bg", Some("ui.statusbar.bg"));
        reg.token("ui.statusbar.bg", Some("ui.bg"));
        reg.token("statusbar.fg", Some("ui.statusbar.fg"));
        reg.token("ui.statusbar.fg", Some("ui.fg"));
        reg.token("statusbar.accent", Some("ui.accent"));
    }

    fn create(&mut self, kind: &str, config: &Value, cx: &mut Ctx) -> Option<Box<dyn Component>> {
        if kind != "statusbar" {
            return None;
        }
        Some(Box::new(Statusbar::from_config(config, cx.waker())))
    }

    fn command(&mut self, cmd: &Command, _cx: &mut Ctx) -> Result<(), String> {
        Err(format!("unknown statusbar command: {}", cmd.name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Segment {
    Title,
    Tabs,
    Clock,
}

struct StatusbarConfig {
    left: Vec<Segment>,
    right: Vec<Segment>,
    metrics: TextMetrics,
    warnings: Vec<String>,
}

struct Statusbar {
    left: Vec<Segment>,
    right: Vec<Segment>,
    metrics: TextMetrics,
    title: String,
    tab_active: Option<usize>,
    tab_total: usize,
    clock_text: String,
    clock: Option<ClockHandle>,
    damaged: bool,
}

impl Statusbar {
    fn from_config(config: &Value, waker: Waker) -> Self {
        let parsed = parse_config(config);
        for warning in &parsed.warnings {
            eprintln!("statusbar: {warning}");
        }
        let has_clock =
            parsed.left.contains(&Segment::Clock) || parsed.right.contains(&Segment::Clock);
        let clock = has_clock.then(|| ClockHandle::start(waker));
        let clock_text = clock
            .as_ref()
            .map_or_else(String::new, ClockHandle::current);
        Self {
            left: parsed.left,
            right: parsed.right,
            metrics: parsed.metrics,
            title: String::new(),
            tab_active: None,
            tab_total: 0,
            clock_text,
            clock,
            damaged: true,
        }
    }

    fn tabs_text(&self) -> String {
        if self.tab_total == 0 {
            return String::new();
        }
        let active = self.tab_active.unwrap_or(1).min(self.tab_total);
        format!("{active}/{}", self.tab_total)
    }

    fn segment_text(&self, seg: Segment) -> String {
        match seg {
            Segment::Title => self.title.clone(),
            Segment::Tabs => self.tabs_text(),
            Segment::Clock => self.clock_text.clone(),
        }
    }

    fn apply_layout_event(&mut self, payload: &Value) -> bool {
        let Some(tabs) = payload.get("tabs").and_then(Value::as_array) else {
            return false;
        };
        let total = tabs.len();
        let active = tabs
            .iter()
            .position(|tab| tab.get("active").and_then(Value::as_bool) == Some(true))
            .map(|idx| idx + 1)
            .or_else(|| (total > 0).then_some(1));
        let title = extract_focused_title(tabs);
        let changed = title != self.title || active != self.tab_active || total != self.tab_total;
        if changed {
            self.title = title;
            self.tab_active = active;
            self.tab_total = total;
            self.damaged = true;
        }
        changed
    }

    fn sync_clock(&mut self) -> bool {
        let Some(clock) = &self.clock else {
            return false;
        };
        let latest = clock.current();
        if latest != self.clock_text {
            self.clock_text = latest;
            self.damaged = true;
            return true;
        }
        false
    }
}

impl Component for Statusbar {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled {
        let Event::Bus(BusEvent { name, payload }) = ev else {
            return Handled::No;
        };
        match name.as_str() {
            "layout.changed" => {
                if self.apply_layout_event(payload)
                    && let Some(slot) = cx.slot
                {
                    cx.effect(Effect::Damage(slot));
                }
                Handled::Yes
            }
            "app.sync" => {
                if self.sync_clock()
                    && let Some(slot) = cx.slot
                {
                    cx.effect(Effect::Damage(slot));
                }
                Handled::Yes
            }
            _ => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        self.damaged = false;
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        scene.rect(area, theme.color("statusbar.bg"));

        let pad_x = self.metrics.cell_width;
        let inner_w = (area.w - pad_x * 2.0).max(0.0);
        if inner_w <= 0.0 {
            return;
        }
        let inner_x = area.x + pad_x;
        let gap = self.metrics.cell_width * 2.0;

        let left_items: Vec<_> = self
            .left
            .iter()
            .filter_map(|&seg| {
                let text = self.segment_text(seg);
                (!text.is_empty()).then_some((seg, text))
            })
            .collect();
        let right_items: Vec<_> = self
            .right
            .iter()
            .filter_map(|&seg| {
                let text = self.segment_text(seg);
                (!text.is_empty()).then_some((seg, text))
            })
            .collect();

        if left_items.is_empty() && right_items.is_empty() {
            return;
        }

        let (left_fitted, right_fitted) =
            fit_segments(&left_items, &right_items, inner_w, gap, self.metrics);

        let text_y = area.y + ((area.h - self.metrics.cell_height) * 0.5).max(0.0);
        let font_size = self.metrics.font_size();

        scene.clipped(area, |scene| {
            let mut x = inner_x;
            let mut left_end = inner_x;
            for (idx, (seg, text, w)) in left_fitted.iter().enumerate() {
                if idx > 0 {
                    x += gap;
                }
                scene.text(
                    Point::new(x, text_y),
                    text,
                    segment_style(*seg, font_size, theme),
                );
                x += *w;
                left_end = x;
            }

            if !right_fitted.is_empty() {
                let right_w: f32 = right_fitted.iter().map(|(_, _, w)| *w).sum::<f32>()
                    + gap * right_fitted.len().saturating_sub(1) as f32;
                let min_rx = if left_fitted.is_empty() {
                    inner_x
                } else {
                    left_end + gap
                };
                let mut rx = (inner_x + inner_w - right_w).max(min_rx);
                for (idx, (seg, text, w)) in right_fitted.iter().enumerate() {
                    if idx > 0 {
                        rx += gap;
                    }
                    scene.text(
                        Point::new(rx, text_y),
                        text,
                        segment_style(*seg, font_size, theme),
                    );
                    rx += *w;
                }
            }
        });
    }

    fn damaged(&self) -> bool {
        self.damaged
    }
}

type FittedSegments = Vec<(Segment, String, f32)>;

fn fit_segments(
    left: &[(Segment, String)],
    right: &[(Segment, String)],
    inner_w: f32,
    gap: f32,
    metrics: TextMetrics,
) -> (FittedSegments, FittedSegments) {
    let internal_gaps = left.len().saturating_sub(1) + right.len().saturating_sub(1);
    let between_gap = usize::from(!left.is_empty() && !right.is_empty());
    let total_gaps_w = gap * (internal_gaps + between_gap) as f32;
    let avail_text_w = (inner_w - total_gaps_w).max(0.0);

    let mut non_title_w = 0.0;
    let mut title_count = 0usize;
    for (seg, text) in left.iter().chain(right.iter()) {
        if *seg == Segment::Title {
            title_count += 1;
        } else {
            non_title_w += metrics.text_width(text);
        }
    }

    if non_title_w <= avail_text_w {
        let title_budget = if title_count > 0 {
            (avail_text_w - non_title_w) / title_count as f32
        } else {
            0.0
        };
        let fit_one = |&(seg, ref text): &(Segment, String)| -> Option<(Segment, String, f32)> {
            let out = if seg == Segment::Title {
                truncate_ellipsis(text, title_budget, metrics.cell_width)
            } else {
                text.clone()
            };
            (!out.is_empty()).then(|| {
                let w = metrics.text_width(&out);
                (seg, out, w)
            })
        };
        return (
            left.iter().filter_map(fit_one).collect(),
            right.iter().filter_map(fit_one).collect(),
        );
    }

    let mut budget = inner_w;
    let mut first = true;
    let mut push_non_title = |items: &[(Segment, String)]| -> FittedSegments {
        let mut out = Vec::new();
        for (seg, text) in items {
            if *seg == Segment::Title {
                continue;
            }
            let need_gap = if first { 0.0 } else { gap };
            if budget <= need_gap {
                break;
            }
            let max_w = budget - need_gap;
            let fitted = truncate_ellipsis(text, max_w, metrics.cell_width);
            if fitted.is_empty() {
                continue;
            }
            let w = metrics.text_width(&fitted);
            budget = (budget - need_gap - w).max(0.0);
            first = false;
            out.push((*seg, fitted, w));
        }
        out
    };

    let l = push_non_title(left);
    let r = push_non_title(right);
    (l, r)
}

fn segment_style(seg: Segment, size: f32, theme: &Theme) -> TextStyle {
    let (weight, color) = match seg {
        Segment::Title => (Weight::Regular, theme.color("statusbar.fg")),
        Segment::Tabs => (Weight::Medium, theme.color("statusbar.accent")),
        Segment::Clock => (Weight::Medium, theme.color("statusbar.fg")),
    };
    TextStyle {
        family: None,
        size,
        weight,
        italic: false,
        color,
    }
}

fn parse_config(config: &Value) -> StatusbarConfig {
    let cw = config
        .get("cell_width")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_CELL_W);
    let ch = config
        .get("cell_height")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_CELL_H);
    let metrics = TextMetrics::new(cw, ch);

    let mut warnings = Vec::new();
    let has_left = config.get("left").is_some();
    let has_right = config.get("right").is_some();
    let (left, right) = if !has_left && !has_right {
        (vec![Segment::Title], vec![Segment::Tabs, Segment::Clock])
    } else {
        (
            parse_side(config.get("left"), "left", &mut warnings),
            parse_side(config.get("right"), "right", &mut warnings),
        )
    };

    StatusbarConfig {
        left,
        right,
        metrics,
        warnings,
    }
}

fn parse_side(val: Option<&Value>, side: &str, warnings: &mut Vec<String>) -> Vec<Segment> {
    let Some(val) = val else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        warnings.push(format!("{side} must be a list of segment names"));
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item.as_str() {
            Some("title") => out.push(Segment::Title),
            Some("tabs") => out.push(Segment::Tabs),
            Some("clock") => out.push(Segment::Clock),
            Some(other) => warnings.push(format!("unknown segment {other:?} ignored")),
            None => warnings.push(format!("non-string segment in {side} ignored")),
        }
    }
    out
}

fn extract_focused_title(tabs: &[Value]) -> String {
    let pane_title = |tab: &Value| {
        tab.get("panes")
            .and_then(Value::as_array)?
            .iter()
            .find(|p| p.get("focused").and_then(Value::as_bool) == Some(true))
            .map(|p| {
                let title = p.get("title").and_then(Value::as_str).unwrap_or("");
                if !title.is_empty() {
                    return title.to_owned();
                }
                let tab_title = tab.get("title").and_then(Value::as_str).unwrap_or("");
                if !tab_title.is_empty() {
                    return tab_title.to_owned();
                }
                p.get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            })
    };

    if let Some(found) = tabs.iter().find_map(pane_title) {
        return found;
    }
    tabs.iter()
        .find(|tab| tab.get("active").and_then(Value::as_bool) == Some(true))
        .and_then(|tab| tab.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;
    use term_core::{Color, Prim, Registry, SlotId, ThemeValue};

    use super::*;

    fn test_theme() -> Theme {
        let mut reg = Registry::default();
        StatusbarModule.register(&mut reg.for_module(0, "statusbar"));
        Theme::new(
            HashMap::from([
                (
                    "ui.bg".into(),
                    ThemeValue::Color(Color::from_hex("#101012").unwrap()),
                ),
                (
                    "ui.fg".into(),
                    ThemeValue::Color(Color::from_hex("#cccccc").unwrap()),
                ),
                (
                    "ui.accent".into(),
                    ThemeValue::Color(Color::from_hex("#7799cc").unwrap()),
                ),
            ]),
            &reg.tokens,
        )
    }

    fn text_prims(scene: &Scene) -> Vec<(f32, String, Color)> {
        scene
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { pos, text, style } => Some((pos.x, text.clone(), style.color)),
                _ => None,
            })
            .collect()
    }

    fn statusbar_with(cfg: Value) -> Statusbar {
        let mut bar = Statusbar::from_config(&cfg, Waker::new(|| {}));
        bar.title = "nvim src/main.rs".into();
        bar.tab_active = Some(2);
        bar.tab_total = 5;
        bar.clock_text = "12:34".into();
        bar
    }

    #[test]
    fn draws_segments_in_config_order() {
        let mut bar = statusbar_with(json!({
            "left": ["clock", "title"],
            "right": ["tabs"],
            "cell_width": 8.0,
            "cell_height": 16.0
        }));
        let theme = test_theme();
        let mut scene = Scene::default();
        let area = Rect::new(0.0, 576.0, 800.0, 24.0);
        bar.draw(area, &mut scene, &theme);

        let texts = text_prims(&scene);
        let labels: Vec<&str> = texts.iter().map(|(_, t, _)| t.as_str()).collect();
        assert_eq!(labels, ["12:34", "nvim src/main.rs", "2/5"]);
        assert!(texts[0].0 < texts[1].0);
        assert!(texts[1].0 < texts[2].0);
        assert_eq!(texts[2].0, 800.0 - 8.0 - 3.0 * 8.0);
        assert_eq!(texts[2].2, theme.color("statusbar.accent"));
        assert!(!bar.damaged());
    }

    #[test]
    fn truncates_title_before_other_segments() {
        let mut bar = statusbar_with(json!({
            "left": ["title"],
            "right": ["tabs", "clock"],
            "cell_width": 8.0,
            "cell_height": 16.0
        }));
        bar.title = "a-very-long-workspace-pane-title-that-will-not-fit".into();
        let theme = test_theme();
        let mut scene = Scene::default();
        let area = Rect::new(0.0, 0.0, 240.0, 24.0);
        bar.draw(area, &mut scene, &theme);

        let texts = text_prims(&scene);
        assert_eq!(texts.len(), 3);
        assert!(texts[0].1.ends_with('…'));
        assert!(texts[0].1.chars().count() < bar.title.chars().count());
        assert_eq!(texts[1].1, "2/5");
        assert_eq!(texts[2].1, "12:34");
        let title_right = texts[0].0 + texts[0].1.chars().count() as f32 * 8.0;
        assert!(title_right + 16.0 <= texts[1].0);

        scene.clear();
        bar.draw(Rect::new(0.0, 0.0, 100.0, 24.0), &mut scene, &theme);
        let tiny_labels: Vec<String> = text_prims(&scene).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(tiny_labels, ["2/5", "12:34"]);
    }

    #[test]
    fn unknown_segments_are_ignored_with_warning() {
        let cfg = json!({
            "left": ["bogus", "title"],
            "right": ["tabs", "nope"],
            "cell_width": 8.0,
            "cell_height": 16.0
        });
        let parsed = parse_config(&cfg);
        assert_eq!(parsed.left, vec![Segment::Title]);
        assert_eq!(parsed.right, vec![Segment::Tabs]);
        assert_eq!(parsed.warnings.len(), 2);
        assert!(parsed.warnings[0].contains("bogus"));
        assert!(parsed.warnings[1].contains("nope"));

        let mut bar = statusbar_with(cfg);
        let mut scene = Scene::default();
        bar.draw(Rect::new(0.0, 0.0, 400.0, 24.0), &mut scene, &test_theme());
        let labels: Vec<String> = text_prims(&scene).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(labels, ["nvim src/main.rs", "2/5"]);
    }

    #[test]
    fn layout_changed_updates_title_and_tabs_and_tracks_damage() {
        let mut bar = Statusbar::from_config(
            &json!({"left": ["title"], "right": ["tabs"]}),
            Waker::new(|| {}),
        );
        bar.damaged = false;

        let mut cx = Ctx::new(Some(SlotId(9)), false, Waker::new(|| {}));
        let ev = Event::Bus(BusEvent {
            name: "layout.changed".into(),
            payload: json!({
                "tabs": [
                    { "active": false, "title": "one", "panes": [{ "slot": 1, "kind": "shell", "title": "one", "focused": false }] },
                    { "active": true, "title": "two", "panes": [{ "slot": 2, "kind": "shell", "title": "cargo test", "focused": true }] },
                    { "active": false, "title": "three", "panes": [{ "slot": 3, "kind": "shell", "title": "three", "focused": false }] }
                ],
                "zones": [{ "name": "statusbar", "visible": true }]
            }),
        });
        assert_eq!(bar.on_event(&ev, &mut cx), Handled::Yes);
        assert!(bar.damaged());
        assert_eq!(bar.title, "cargo test");
        assert_eq!(bar.tabs_text(), "2/3");
        assert!(cx.take_effects().contains(&Effect::Damage(SlotId(9))));

        bar.damaged = false;
        assert_eq!(bar.on_event(&ev, &mut cx), Handled::Yes);
        assert!(!bar.damaged());
    }

    #[test]
    fn theme_tokens_prefer_ui_statusbar_and_fall_back_to_ui() {
        let mut reg = Registry::default();
        StatusbarModule.register(&mut reg.for_module(0, "statusbar"));

        let base_only = test_theme();
        assert_eq!(
            base_only.color("statusbar.bg"),
            Color::from_hex("#101012").unwrap()
        );
        assert_eq!(
            base_only.color("statusbar.fg"),
            Color::from_hex("#cccccc").unwrap()
        );
        assert_eq!(
            base_only.color("statusbar.accent"),
            Color::from_hex("#7799cc").unwrap()
        );

        let with_ui_statusbar = Theme::new(
            HashMap::from([
                (
                    "ui.bg".into(),
                    ThemeValue::Color(Color::from_hex("#101012").unwrap()),
                ),
                (
                    "ui.statusbar.bg".into(),
                    ThemeValue::Color(Color::from_hex("#141417").unwrap()),
                ),
                (
                    "ui.statusbar.fg".into(),
                    ThemeValue::Color(Color::from_hex("#a8a8a8").unwrap()),
                ),
                (
                    "ui.accent".into(),
                    ThemeValue::Color(Color::from_hex("#7799cc").unwrap()),
                ),
            ]),
            &reg.tokens,
        );
        assert_eq!(
            with_ui_statusbar.color("statusbar.bg"),
            Color::from_hex("#141417").unwrap()
        );
        assert_eq!(
            with_ui_statusbar.color("statusbar.fg"),
            Color::from_hex("#a8a8a8").unwrap()
        );
        assert!(with_ui_statusbar.missing(&reg.tokens).is_empty());
    }

    #[test]
    fn app_sync_updates_clock_only_when_minute_changed() {
        let mut bar =
            Statusbar::from_config(&json!({"left": [], "right": ["clock"]}), Waker::new(|| {}));
        bar.damaged = false;
        let current_clock = bar.clock.as_ref().unwrap().current();
        assert_eq!(bar.clock_text, current_clock);

        let mut cx = Ctx::new(Some(SlotId(4)), false, Waker::new(|| {}));
        let sync = Event::Bus(BusEvent {
            name: "app.sync".into(),
            payload: Value::Null,
        });
        assert_eq!(bar.on_event(&sync, &mut cx), Handled::Yes);
        assert!(!bar.damaged());

        let next = if bar.clock_text == "23:59" {
            "00:00"
        } else {
            "23:59"
        };
        bar.clock.as_ref().unwrap().set_time_for_test(next);
        assert_eq!(bar.on_event(&sync, &mut cx), Handled::Yes);
        assert!(bar.damaged());
        assert_eq!(bar.clock_text, next);
        assert!(cx.take_effects().contains(&Effect::Damage(SlotId(4))));
    }
}
