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
        reg.subscribe("usage.changed");
        reg.subscribe("inbox.changed");
        reg.subscribe("app.sync");
        reg.token("statusbar.bg", Some("ui.statusbar.bg"));
        reg.token("ui.statusbar.bg", Some("ui.bg"));
        reg.token("statusbar.fg", Some("ui.statusbar.fg"));
        reg.token("ui.statusbar.fg", Some("ui.fg"));
        reg.token("statusbar.accent", Some("ui.accent"));
        reg.token("usage.ok", Some("statusbar.fg"));
        reg.token("usage.warn", Some("statusbar.accent"));
        reg.token("usage.over", Some("statusbar.accent"));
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
    Usage,
    Inbox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UsageLevel {
    NoData,
    Ok,
    Warn,
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemKind {
    Title,
    Tabs,
    Clock,
    Usage(UsageLevel),
    Inbox,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UsageEntry {
    text: String,
    level: UsageLevel,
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
    usage: Vec<UsageEntry>,
    inbox_text: String,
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
            usage: Vec::new(),
            inbox_text: String::new(),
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

    fn collect_items(&self, side: &[Segment]) -> Vec<(ItemKind, String)> {
        let mut out = Vec::new();
        for &seg in side {
            match seg {
                Segment::Title if !self.title.is_empty() => {
                    out.push((ItemKind::Title, self.title.clone()));
                }
                Segment::Tabs => {
                    let text = self.tabs_text();
                    if !text.is_empty() {
                        out.push((ItemKind::Tabs, text));
                    }
                }
                Segment::Clock if !self.clock_text.is_empty() => {
                    out.push((ItemKind::Clock, self.clock_text.clone()));
                }
                Segment::Usage => {
                    for entry in &self.usage {
                        out.push((ItemKind::Usage(entry.level), entry.text.clone()));
                    }
                }
                Segment::Inbox if !self.inbox_text.is_empty() => {
                    out.push((ItemKind::Inbox, self.inbox_text.clone()));
                }
                _ => {}
            }
        }
        out
    }

    fn apply_usage_event(&mut self, payload: &Value) -> bool {
        let Some(map) = payload.as_object() else {
            return false;
        };
        let parsed: Vec<UsageEntry> = map
            .iter()
            .filter_map(|(name, val)| {
                if val.is_null() {
                    return Some(UsageEntry {
                        text: format!("{name} sin datos"),
                        level: UsageLevel::NoData,
                    });
                }
                let h5 = val
                    .get("h5")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite())?;
                let d7 = val
                    .get("d7")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite())?;
                let level = match val.get("level").and_then(Value::as_str) {
                    Some("over") => UsageLevel::Over,
                    Some("warn") => UsageLevel::Warn,
                    _ => UsageLevel::Ok,
                };
                Some(UsageEntry {
                    text: format!(
                        "{name} {} % · 7d {} %",
                        h5.round() as i64,
                        d7.round() as i64
                    ),
                    level,
                })
            })
            .collect();
        if parsed != self.usage {
            self.usage = parsed;
            self.damaged = true;
            return true;
        }
        false
    }

    fn apply_inbox_event(&mut self, payload: &Value) -> bool {
        let Some(map) = payload.as_object() else {
            return false;
        };
        let mut counts = std::collections::BTreeMap::new();
        for (name, val) in map {
            if let Some(count) = val.as_u64().filter(|&n| n > 0) {
                counts.insert(name.as_str(), count);
            }
        }
        let next = if counts.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = counts
                .into_iter()
                .map(|(name, count)| format!("{name} {count}"))
                .collect();
            format!("✉ {}", parts.join(" · "))
        };
        if next != self.inbox_text {
            self.inbox_text = next;
            self.damaged = true;
            return true;
        }
        false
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
            "usage.changed" => {
                if self.apply_usage_event(payload)
                    && let Some(slot) = cx.slot
                {
                    cx.effect(Effect::Damage(slot));
                }
                Handled::Yes
            }
            "inbox.changed" => {
                if self.apply_inbox_event(payload)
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

        let left_items = self.collect_items(&self.left);
        let right_items = self.collect_items(&self.right);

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

type FittedSegments = Vec<(ItemKind, String, f32)>;

fn gap_count(left_len: usize, right_len: usize) -> usize {
    left_len.saturating_sub(1)
        + right_len.saturating_sub(1)
        + usize::from(left_len > 0 && right_len > 0)
}

fn fit_item(
    kind: ItemKind,
    text: &str,
    max_w: f32,
    metrics: TextMetrics,
) -> Option<(ItemKind, String, f32)> {
    let out = truncate_ellipsis(text, max_w, metrics.cell_width);
    (!out.is_empty()).then(|| {
        let w = metrics.text_width(&out);
        (kind, out, w)
    })
}

fn side_stats(items: &[(ItemKind, String)], metrics: TextMetrics) -> (usize, usize, f32) {
    let mut titles = 0;
    let mut non_titles = 0;
    let mut non_title_w = 0.0;
    for (kind, text) in items {
        if *kind == ItemKind::Title {
            titles += 1;
        } else {
            non_titles += 1;
            non_title_w += metrics.text_width(text);
        }
    }
    (titles, non_titles, non_title_w)
}

fn fit_segments(
    left: &[(ItemKind, String)],
    right: &[(ItemKind, String)],
    inner_w: f32,
    gap: f32,
    metrics: TextMetrics,
) -> (FittedSegments, FittedSegments) {
    let (left_t, left_nt, left_nt_w) = side_stats(left, metrics);
    let (right_t, right_nt, right_nt_w) = side_stats(right, metrics);
    let title_count = left_t + right_t;
    let non_title_w = left_nt_w + right_nt_w;

    let avail_with_title = inner_w - gap * gap_count(left.len(), right.len()) as f32;
    if title_count > 0 && non_title_w + title_count as f32 * metrics.cell_width <= avail_with_title
    {
        let title_budget = (avail_with_title - non_title_w) / title_count as f32;
        let fit_side = |items: &[(ItemKind, String)]| -> FittedSegments {
            items
                .iter()
                .filter_map(|(kind, text)| {
                    let max_w = if *kind == ItemKind::Title {
                        title_budget
                    } else {
                        inner_w
                    };
                    fit_item(*kind, text, max_w, metrics)
                })
                .collect()
        };
        return (fit_side(left), fit_side(right));
    }

    let nt_gaps = gap * gap_count(left_nt, right_nt) as f32;
    let mut budget = inner_w;
    let mut first = true;
    let nt_all_fit = non_title_w + nt_gaps <= inner_w;
    let mut fit_nt =
        |items: &[(ItemKind, String)], trailing: &[(ItemKind, String)]| -> FittedSegments {
            let mut out = Vec::new();
            let mut i = 0;
            while i < items.len() {
                let (kind, text) = &items[i];
                if *kind == ItemKind::Title {
                    i += 1;
                    continue;
                }
                if matches!(kind, ItemKind::Usage(_)) {
                    let mut j = i + 1;
                    while j < items.len() && matches!(items[j].0, ItemKind::Usage(_)) {
                        j += 1;
                    }
                    let need_gap = if first { 0.0 } else { gap };
                    let avail = (budget - need_gap).max(0.0);
                    if avail < metrics.cell_width {
                        break;
                    }
                    let block_budget = if nt_all_fit {
                        avail
                    } else {
                        let later_w = other_items_width(&items[j..], gap, metrics)
                            + other_items_width(trailing, gap, metrics);
                        let reserve = if avail >= later_w + metrics.cell_width {
                            later_w
                        } else {
                            0.0
                        };
                        avail - reserve
                    };
                    let fitted_block = fit_usage_block(&items[i..j], block_budget, gap, metrics);
                    if !fitted_block.is_empty() {
                        let block_w = fitted_block.iter().map(|(_, _, w)| *w).sum::<f32>()
                            + gap * fitted_block.len().saturating_sub(1) as f32;
                        budget = (budget - need_gap - block_w).max(0.0);
                        first = false;
                        out.extend(fitted_block);
                    }
                    i = j;
                    continue;
                }
                let max_w = if nt_all_fit {
                    inner_w
                } else {
                    let need_gap = if first { 0.0 } else { gap };
                    if budget <= need_gap {
                        break;
                    }
                    budget - need_gap
                };
                if let Some(fitted) = fit_item(*kind, text, max_w, metrics) {
                    if !nt_all_fit {
                        let need_gap = if first { 0.0 } else { gap };
                        budget = (budget - need_gap - fitted.2).max(0.0);
                        first = false;
                    }
                    out.push(fitted);
                }
                i += 1;
            }
            out
        };

    (fit_nt(left, right), fit_nt(right, &[]))
}

fn other_items_width(items: &[(ItemKind, String)], gap: f32, metrics: TextMetrics) -> f32 {
    items
        .iter()
        .filter(|(kind, _)| *kind != ItemKind::Title && !matches!(kind, ItemKind::Usage(_)))
        .map(|(_, text)| gap + metrics.text_width(text))
        .sum()
}

fn usage_severity(level: UsageLevel) -> u8 {
    match level {
        UsageLevel::NoData => 0,
        UsageLevel::Ok => 1,
        UsageLevel::Warn => 2,
        UsageLevel::Over => 3,
    }
}

fn worst_usage_level(items: &[(ItemKind, String)]) -> UsageLevel {
    items
        .iter()
        .filter_map(|(kind, _)| match kind {
            ItemKind::Usage(level) => Some(*level),
            _ => None,
        })
        .max_by_key(|level| usage_severity(*level))
        .unwrap_or(UsageLevel::NoData)
}

fn fit_usage_block(
    items: &[(ItemKind, String)],
    max_w: f32,
    gap: f32,
    metrics: TextMetrics,
) -> FittedSegments {
    if items.is_empty() || max_w < metrics.cell_width {
        return Vec::new();
    }
    let full_w: f32 = items
        .iter()
        .map(|(_, text)| metrics.text_width(text))
        .sum::<f32>()
        + gap * (items.len() - 1) as f32;
    if full_w <= max_w {
        return items
            .iter()
            .map(|(kind, text)| (*kind, text.clone(), metrics.text_width(text)))
            .collect();
    }
    if items.len() == 1 {
        return fit_item(items[0].0, &items[0].1, max_w, metrics)
            .into_iter()
            .collect();
    }
    for visible in (1..items.len()).rev() {
        let hidden = items.len() - visible;
        let suffix = format!("+{hidden}");
        let suffix_w = metrics.text_width(&suffix);
        let prefix_w: f32 = items[..visible]
            .iter()
            .map(|(_, text)| metrics.text_width(text))
            .sum::<f32>()
            + gap * visible as f32;
        if prefix_w + suffix_w <= max_w {
            let mut out: FittedSegments = items[..visible]
                .iter()
                .map(|(kind, text)| (*kind, text.clone(), metrics.text_width(text)))
                .collect();
            out.push((
                ItemKind::Usage(worst_usage_level(&items[visible..])),
                suffix,
                suffix_w,
            ));
            return out;
        }
    }
    let suffix = format!("+{}", items.len() - 1);
    let suffix_w = metrics.text_width(&suffix);
    let first_budget = max_w - gap - suffix_w;
    if first_budget >= metrics.cell_width
        && let Some(first_fitted) = fit_item(items[0].0, &items[0].1, first_budget, metrics)
    {
        return vec![
            first_fitted,
            (
                ItemKind::Usage(worst_usage_level(&items[1..])),
                suffix,
                suffix_w,
            ),
        ];
    }
    fit_item(
        ItemKind::Usage(worst_usage_level(items)),
        &format!("+{}", items.len()),
        max_w,
        metrics,
    )
    .into_iter()
    .collect()
}

fn segment_style(kind: ItemKind, size: f32, theme: &Theme) -> TextStyle {
    let (weight, color) = match kind {
        ItemKind::Title => (Weight::Regular, theme.color("statusbar.fg")),
        ItemKind::Tabs => (Weight::Medium, theme.color("statusbar.accent")),
        ItemKind::Clock => (Weight::Medium, theme.color("statusbar.fg")),
        ItemKind::Usage(UsageLevel::NoData) => (Weight::Regular, theme.color("statusbar.fg")),
        ItemKind::Usage(UsageLevel::Ok) => (Weight::Medium, theme.color("usage.ok")),
        ItemKind::Usage(UsageLevel::Warn) => (Weight::Medium, theme.color("usage.warn")),
        ItemKind::Usage(UsageLevel::Over) => (Weight::Bold, theme.color("usage.over")),
        ItemKind::Inbox => (Weight::Medium, theme.color("statusbar.accent")),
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
        (
            vec![Segment::Title],
            vec![
                Segment::Inbox,
                Segment::Usage,
                Segment::Tabs,
                Segment::Clock,
            ],
        )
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
            Some("usage") => out.push(Segment::Usage),
            Some("inbox") => out.push(Segment::Inbox),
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
        bar.draw(Rect::new(0.0, 0.0, 96.0, 24.0), &mut scene, &theme);
        let tiny = text_prims(&scene);
        assert_eq!(tiny.len(), 2);
        assert_eq!((tiny[0].0, tiny[0].1.as_str()), (8.0, "2/5"));
        assert_eq!((tiny[1].0, tiny[1].1.as_str()), (48.0, "12:34"));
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

    #[test]
    fn usage_segment_formats_accounts_no_data_and_level_tokens() {
        let mut reg = Registry::default();
        StatusbarModule.register(&mut reg.for_module(0, "statusbar"));
        assert!(reg.subscribers("usage.changed").any(|m| m == 0));

        let theme = Theme::new(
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
                (
                    "usage.ok".into(),
                    ThemeValue::Color(Color::from_hex("#44aa44").unwrap()),
                ),
                (
                    "usage.warn".into(),
                    ThemeValue::Color(Color::from_hex("#cc9933").unwrap()),
                ),
                (
                    "usage.over".into(),
                    ThemeValue::Color(Color::from_hex("#cc4444").unwrap()),
                ),
            ]),
            &reg.tokens,
        );
        assert!(theme.missing(&reg.tokens).is_empty());

        let mut bar = Statusbar::from_config(
            &json!({"left": [], "right": ["usage", "tabs"], "cell_width": 8.0, "cell_height": 16.0}),
            Waker::new(|| {}),
        );
        bar.tab_active = Some(1);
        bar.tab_total = 2;
        bar.damaged = false;

        let mut cx = Ctx::new(Some(SlotId(7)), false, Waker::new(|| {}));
        let ev = Event::Bus(BusEvent {
            name: "usage.changed".into(),
            payload: json!({
                "main": { "h5": 34, "d7": 61, "level": "ok" },
                "alt": { "h5": 82, "d7": 40, "level": "warn" },
                "cap": { "h5": 96, "d7": 70, "level": "over" },
                "idle": null
            }),
        });
        assert_eq!(bar.on_event(&ev, &mut cx), Handled::Yes);
        assert!(bar.damaged());
        assert!(cx.take_effects().contains(&Effect::Damage(SlotId(7))));

        let mut scene = Scene::default();
        bar.draw(Rect::new(0.0, 0.0, 900.0, 24.0), &mut scene, &theme);
        assert!(!bar.damaged());
        let texts = text_prims(&scene);
        assert_eq!(
            texts
                .iter()
                .map(|(_, t, c)| (t.as_str(), *c))
                .collect::<Vec<_>>(),
            vec![
                ("alt 82 % · 7d 40 %", theme.color("usage.warn")),
                ("cap 96 % · 7d 70 %", theme.color("usage.over")),
                ("idle sin datos", theme.color("statusbar.fg")),
                ("main 34 % · 7d 61 %", theme.color("usage.ok")),
                ("1/2", theme.color("statusbar.accent")),
            ]
        );

        assert_eq!(bar.on_event(&ev, &mut cx), Handled::Yes);
        assert!(!bar.damaged());
        assert!(cx.take_effects().is_empty());
    }

    #[test]
    fn usage_segment_clips_as_a_block_without_dropping_silently() {
        let theme = test_theme();
        let mut bar = Statusbar::from_config(
            &json!({"left": [], "right": ["usage", "tabs"], "cell_width": 8.0, "cell_height": 16.0}),
            Waker::new(|| {}),
        );
        bar.tab_active = Some(1);
        bar.tab_total = 3;

        let mut cx = Ctx::new(Some(SlotId(8)), false, Waker::new(|| {}));
        bar.on_event(
            &Event::Bus(BusEvent {
                name: "usage.changed".into(),
                payload: json!({
                    "alpha": { "h5": 10, "d7": 20, "level": "ok" },
                    "beta": { "h5": 82, "d7": 40, "level": "warn" },
                    "gamma": { "h5": 96, "d7": 70, "level": "over" }
                }),
            }),
            &mut cx,
        );

        let mut scene = Scene::default();
        bar.draw(Rect::new(0.0, 0.0, 280.0, 24.0), &mut scene, &theme);
        let texts = text_prims(&scene);
        let labels: Vec<&str> = texts.iter().map(|(_, t, _)| t.as_str()).collect();
        assert_eq!(labels, ["alpha 10 % · 7d 20 %", "+2", "1/3"]);
        assert_eq!(texts[1].2, theme.color("usage.over"));
        for (x, text, _) in &texts {
            let right = *x + text.chars().count() as f32 * 8.0;
            assert!(right <= 280.0 - 8.0 + 0.01);
        }

        scene.clear();
        bar.draw(Rect::new(0.0, 0.0, 48.0, 24.0), &mut scene, &theme);
        let tiny = text_prims(&scene);
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny[0].1, "+3");
    }

    #[test]
    fn real_base_theme_resolves_all_statusbar_and_usage_tokens() {
        let mut reg = Registry::default();
        StatusbarModule.register(&mut reg.for_module(0, "statusbar"));

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (values, errors) = term_config::load_theme(&root, "base");
        assert!(errors.is_empty(), "errors: {errors:?}");
        let theme = Theme::new(values, &reg.tokens);
        assert!(theme.missing(&reg.tokens).is_empty());
        assert_ne!(theme.color("usage.ok"), Color::TRANSPARENT);
        assert_ne!(theme.color("usage.warn"), Color::TRANSPARENT);
        assert_ne!(theme.color("usage.over"), Color::TRANSPARENT);
        assert_ne!(theme.color("usage.ok"), theme.color("usage.warn"));
        assert_ne!(theme.color("usage.warn"), theme.color("usage.over"));
    }

    #[test]
    fn inbox_segment_formats_counts_and_hides_when_empty() {
        let mut reg = Registry::default();
        StatusbarModule.register(&mut reg.for_module(0, "statusbar"));
        assert!(reg.subscribers("inbox.changed").any(|m| m == 0));

        let theme = test_theme();
        let mut bar = Statusbar::from_config(
            &json!({"left": ["title"], "right": ["inbox", "tabs"], "cell_width": 8.0, "cell_height": 16.0}),
            Waker::new(|| {}),
        );
        bar.title = "shell".into();
        bar.tab_active = Some(1);
        bar.tab_total = 2;
        bar.damaged = false;

        let mut cx = Ctx::new(Some(SlotId(5)), false, Waker::new(|| {}));
        let ev = Event::Bus(BusEvent {
            name: "inbox.changed".into(),
            payload: json!({ "codex": 1, "claude": 3, "agy": 0 }),
        });
        assert_eq!(bar.on_event(&ev, &mut cx), Handled::Yes);
        assert!(bar.damaged());
        assert!(cx.take_effects().contains(&Effect::Damage(SlotId(5))));

        let mut scene = Scene::default();
        bar.draw(Rect::new(0.0, 0.0, 500.0, 24.0), &mut scene, &theme);
        let texts = text_prims(&scene);
        assert_eq!(
            texts
                .iter()
                .map(|(_, t, c)| (t.as_str(), *c))
                .collect::<Vec<_>>(),
            vec![
                ("shell", theme.color("statusbar.fg")),
                ("✉ claude 3 · codex 1", theme.color("statusbar.accent")),
                ("1/2", theme.color("statusbar.accent")),
            ]
        );

        let clear = Event::Bus(BusEvent {
            name: "inbox.changed".into(),
            payload: json!({}),
        });
        assert_eq!(bar.on_event(&clear, &mut cx), Handled::Yes);
        assert!(bar.damaged());
        scene.clear();
        bar.draw(Rect::new(0.0, 0.0, 500.0, 24.0), &mut scene, &theme);
        let cleared: Vec<String> = text_prims(&scene).into_iter().map(|(_, t, _)| t).collect();
        assert_eq!(cleared, ["shell", "1/2"]);
    }
}
