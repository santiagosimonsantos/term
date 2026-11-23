use std::collections::{BTreeMap, HashSet};

use serde_json::Value;
use term_core::{
    Border, Color, Command, Component, Ctx, Event, Handled, Module, ModuleRegistry, MouseButton,
    MouseEvent, MouseKind, Point, Prim, Rect, Scene, ScrollUnit, TextStyle, Theme, ThemeValue,
    Weight,
};
use term_widgets::{
    ListItem, SelectList, TextMetrics, draw_list, register_tokens, truncate_ellipsis,
};

const PAD: f32 = 8.0;
const ROW_GAP: f32 = 4.0;
const TAB_GAP: f32 = 6.0;

#[derive(Default)]
pub struct SidebarModule;

impl Module for SidebarModule {
    fn name(&self) -> &'static str {
        "sidebar"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("sidebar");
        reg.subscribe("layout.changed");
        reg.subscribe("agents.state");
        register_tokens(reg);
        reg.token("sidebar.bg", Some("ui.sidebar.bg"));
        reg.token("sidebar.fg", Some("ui.sidebar.fg"));
        reg.token("sidebar.muted", Some("ui.muted"));
        reg.token("sidebar.border", Some("ui.border.idle"));
        reg.token("sidebar.opacity", Some("ui.sidebar.opacity"));
        reg.token("agents.state.working", Some("ui.accent"));
        reg.token("agents.state.waiting", Some("ui.accent"));
        reg.token("agents.state.error", Some("ui.accent"));
        reg.token("agents.state.done", Some("ui.accent"));
    }

    fn create(&mut self, kind: &str, config: &Value, _cx: &mut Ctx) -> Option<Box<dyn Component>> {
        if kind != "sidebar" {
            return None;
        }
        Some(Box::new(Sidebar::new(metrics_from_config(config))))
    }

    fn command(&mut self, cmd: &Command, _cx: &mut Ctx) -> Result<(), String> {
        Err(format!("unknown sidebar command: {}", cmd.name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PaneItem {
    slot: u64,
    kind: String,
    title: String,
    focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TabGroup {
    title: String,
    active: bool,
    panes: Vec<PaneItem>,
}

#[derive(Clone, Copy, Debug)]
enum HitTarget {
    Tab { tab: usize, active: bool },
    Pane { tab: usize, active: bool, slot: u64 },
}

#[derive(Clone, Copy, Debug)]
struct HitRect {
    rect: Rect,
    target: HitTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentState {
    Working,
    Waiting,
    Error,
    Done,
}

impl AgentState {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "working" => Some(Self::Working),
            "waiting" => Some(Self::Waiting),
            "error" => Some(Self::Error),
            "done" => Some(Self::Done),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Error => "error",
            Self::Done => "done",
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Working => "agents.state.working",
            Self::Waiting => "agents.state.waiting",
            Self::Error => "agents.state.error",
            Self::Done => "agents.state.done",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PaneAgent {
    state: AgentState,
    since: u64,
    agent: Option<String>,
    account: Option<String>,
    model: Option<String>,
    context_pct: Option<f32>,
    branch: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct AgentsState {
    panes: BTreeMap<u64, PaneAgent>,
    waiting: Vec<u64>,
}

enum SidebarRow<'a> {
    Section {
        label: String,
        color_token: &'static str,
        tab: Option<(usize, bool)>,
    },
    PlainPane {
        tab: usize,
        tab_active: bool,
        pane: &'a PaneItem,
    },
    AgentPane {
        tab: usize,
        tab_active: bool,
        pane: &'a PaneItem,
        agent: &'a PaneAgent,
    },
}

pub struct Sidebar {
    metrics: TextMetrics,
    tabs: Vec<TabGroup>,
    agents: AgentsState,
    hits: Vec<HitRect>,
    scroll: usize,
    scroll_remainder: f32,
    damaged: bool,
}

impl Sidebar {
    pub fn new(metrics: TextMetrics) -> Self {
        Self {
            metrics,
            tabs: Vec::new(),
            agents: AgentsState::default(),
            hits: Vec::new(),
            scroll: 0,
            scroll_remainder: 0.0,
            damaged: true,
        }
    }

    fn build_rows(&self) -> Vec<SidebarRow<'_>> {
        let mut waiting_slots = Vec::new();
        let mut waiting_set = HashSet::new();
        for &slot in &self.agents.waiting {
            if let Some(agent) = self.agents.panes.get(&slot)
                && agent.state == AgentState::Waiting
                && waiting_set.insert(slot)
            {
                waiting_slots.push(slot);
            }
        }
        let mut extra_waiting: Vec<(u64, u64)> = self
            .agents
            .panes
            .iter()
            .filter(|(slot, agent)| {
                agent.state == AgentState::Waiting && !waiting_set.contains(slot)
            })
            .map(|(slot, agent)| (agent.since, *slot))
            .collect();
        extra_waiting.sort();
        for (_, slot) in extra_waiting {
            if waiting_set.insert(slot) {
                waiting_slots.push(slot);
            }
        }

        let mut rows = Vec::new();
        let mut emitted_waiting = HashSet::new();
        let mut waiting_rows = Vec::new();
        for slot in waiting_slots {
            if let Some((tab_idx, tab, pane)) = self.find_pane(slot)
                && let Some(agent) = self.agents.panes.get(&slot)
                && emitted_waiting.insert(slot)
            {
                waiting_rows.push(SidebarRow::AgentPane {
                    tab: tab_idx + 1,
                    tab_active: tab.active,
                    pane,
                    agent,
                });
            }
        }
        if !waiting_rows.is_empty() {
            rows.push(SidebarRow::Section {
                label: format!("Waiting ({})", waiting_rows.len()),
                color_token: "agents.state.waiting",
                tab: None,
            });
            rows.extend(waiting_rows);
        }

        for (tab_idx, tab) in self.tabs.iter().enumerate() {
            let tab_num = tab_idx + 1;
            let remaining: Vec<&PaneItem> = tab
                .panes
                .iter()
                .filter(|pane| !emitted_waiting.contains(&pane.slot))
                .collect();
            if !tab.panes.is_empty() && remaining.is_empty() {
                continue;
            }
            let raw = if tab.title.is_empty() {
                format!("Tab {tab_num}")
            } else {
                format!("{tab_num} · {}", tab.title)
            };
            rows.push(SidebarRow::Section {
                label: raw,
                color_token: if tab.active {
                    "sidebar.fg"
                } else {
                    "sidebar.muted"
                },
                tab: Some((tab_num, tab.active)),
            });
            for pane in remaining {
                if let Some(agent) = self.agents.panes.get(&pane.slot) {
                    rows.push(SidebarRow::AgentPane {
                        tab: tab_num,
                        tab_active: tab.active,
                        pane,
                        agent,
                    });
                } else {
                    rows.push(SidebarRow::PlainPane {
                        tab: tab_num,
                        tab_active: tab.active,
                        pane,
                    });
                }
            }
        }
        rows
    }

    fn find_pane(&self, slot: u64) -> Option<(usize, &TabGroup, &PaneItem)> {
        self.tabs.iter().enumerate().find_map(|(tab_idx, tab)| {
            tab.panes
                .iter()
                .find(|pane| pane.slot == slot)
                .map(|pane| (tab_idx, tab, pane))
        })
    }

    fn max_scroll(&self) -> usize {
        self.build_rows().len().saturating_sub(1)
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.min(self.max_scroll());
    }

    fn mouse(&mut self, mouse: MouseEvent, cx: &mut Ctx) -> Handled {
        match mouse.kind {
            MouseKind::Down(MouseButton::Left) => {
                if let Some(hit) = self.hits.iter().find(|h| h.rect.contains(mouse.pos)) {
                    match hit.target {
                        HitTarget::Tab { tab, active } => {
                            if !active
                                && let Some(cmd) = Command::parse(&format!("tab.select {tab}"))
                            {
                                cx.run(cmd);
                            }
                        }
                        HitTarget::Pane { tab, active, slot } => {
                            if !active
                                && let Some(cmd) = Command::parse(&format!("tab.select {tab}"))
                            {
                                cx.run(cmd);
                            }
                            if let Some(cmd) = Command::parse(&format!("pane.focus {slot}")) {
                                cx.run(cmd);
                            }
                        }
                    }
                    return Handled::Yes;
                }
                Handled::No
            }
            MouseKind::Wheel { dy, unit, .. } => {
                let row_h = (self.metrics.cell_height + 8.0).max(1.0);
                let delta = match unit {
                    ScrollUnit::Lines => dy,
                    ScrollUnit::Pixels => dy / row_h,
                };
                self.scroll_remainder += delta;
                let steps = self.scroll_remainder.trunc() as isize;
                self.scroll_remainder -= steps as f32;
                if steps != 0 {
                    let next = if steps > 0 {
                        self.scroll.saturating_sub(steps as usize)
                    } else {
                        self.scroll.saturating_add((-steps) as usize)
                    }
                    .min(self.max_scroll());
                    if next != self.scroll {
                        self.scroll = next;
                        self.damaged = true;
                    }
                }
                Handled::Yes
            }
            _ => Handled::No,
        }
    }
}

impl Component for Sidebar {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled {
        match ev {
            Event::Bus(bus) if bus.name == "layout.changed" => {
                let parsed = parse_tabs(&bus.payload);
                if parsed != self.tabs {
                    self.tabs = parsed;
                    self.clamp_scroll();
                    self.damaged = true;
                }
                Handled::Yes
            }
            Event::Bus(bus) if bus.name == "agents.state" => {
                let parsed = parse_agents(&bus.payload);
                if parsed != self.agents {
                    self.agents = parsed;
                    self.clamp_scroll();
                    self.damaged = true;
                }
                Handled::Yes
            }
            Event::Mouse(mouse) => self.mouse(*mouse, cx),
            _ => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        self.hits.clear();
        self.damaged = false;
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }

        let mut bg = theme.color("sidebar.bg");
        if let Some(ThemeValue::Number(opacity)) = theme.get("sidebar.opacity") {
            bg.a *= opacity.clamp(0.0, 1.0);
        }
        scene.rect(area, bg);
        if area.w >= 1.0 {
            scene.push(Prim::Line {
                from: Point::new(area.x + area.w - 0.5, area.y),
                to: Point::new(area.x + area.w - 0.5, area.y + area.h),
                width: 1.0,
                color: theme.color("sidebar.border"),
            });
        }

        let inner = area.inset(PAD);
        if inner.w <= 0.0 || inner.h <= 0.0 {
            return;
        }

        let header_h = self.metrics.cell_height + 4.0;
        let bottom = inner.y + inner.h;
        let mut y = inner.y;
        let rows = self.build_rows();
        let start = self.scroll.min(rows.len());
        let visible = &rows[start..];
        let mut hits = Vec::new();
        let mut idx = 0;

        while idx < visible.len() {
            match &visible[idx] {
                SidebarRow::Section {
                    label,
                    color_token,
                    tab,
                } => {
                    if idx > 0 {
                        y += TAB_GAP * 0.5;
                    }
                    if y + header_h > bottom {
                        break;
                    }
                    let fitted = truncate_ellipsis(label, inner.w, self.metrics.cell_width);
                    if !fitted.is_empty() {
                        scene.text(
                            Point::new(inner.x, y + 2.0),
                            fitted,
                            TextStyle {
                                family: None,
                                size: self.metrics.font_size(),
                                weight: if tab.is_none_or(|(_, active)| active) {
                                    Weight::Bold
                                } else {
                                    Weight::Regular
                                },
                                italic: false,
                                color: theme.color(color_token),
                            },
                        );
                    }
                    if let Some((tab_num, active)) = tab {
                        hits.push(HitRect {
                            rect: local_rect(area, Rect::new(inner.x, y, inner.w, header_h)),
                            target: HitTarget::Tab {
                                tab: *tab_num,
                                active: *active,
                            },
                        });
                    }
                    y += header_h;
                    idx += 1;
                }
                SidebarRow::PlainPane { .. } => {
                    let mut end = idx + 1;
                    while end < visible.len()
                        && matches!(visible[end], SidebarRow::PlainPane { .. })
                    {
                        end += 1;
                    }
                    let run = &visible[idx..end];
                    let labels: Vec<String> = run
                        .iter()
                        .filter_map(|row| match row {
                            SidebarRow::PlainPane { pane, .. } => Some(pane_fallback_title(pane)),
                            _ => None,
                        })
                        .collect();
                    let items: Vec<ListItem<'_>> = run
                        .iter()
                        .zip(labels.iter())
                        .filter_map(|(row, label)| match row {
                            SidebarRow::PlainPane { pane, .. } => Some(ListItem {
                                label: label.as_str(),
                                detail: None,
                                badge: Some(pane.kind.as_str()),
                            }),
                            _ => None,
                        })
                        .collect();
                    let selected = run.iter().position(
                        |row| matches!(row, SidebarRow::PlainPane { pane, .. } if pane.focused),
                    );
                    let list_area = Rect::new(inner.x, y, inner.w, (bottom - y).max(0.0));
                    let list_hits = draw_list(
                        scene,
                        list_area,
                        theme,
                        self.metrics,
                        &SelectList {
                            items: &items,
                            selected,
                            scroll: 0,
                        },
                    );
                    if list_hits.is_empty() {
                        break;
                    }
                    for (rect, hit_idx) in &list_hits {
                        if let SidebarRow::PlainPane {
                            tab,
                            tab_active,
                            pane,
                        } = run[*hit_idx]
                        {
                            hits.push(HitRect {
                                rect: local_rect(area, *rect),
                                target: HitTarget::Pane {
                                    tab,
                                    active: tab_active,
                                    slot: pane.slot,
                                },
                            });
                        }
                    }
                    let last = list_hits.last().unwrap().0;
                    y = last.y + last.h + ROW_GAP;
                    if list_hits.len() < run.len() {
                        break;
                    }
                    idx = end;
                }
                SidebarRow::AgentPane {
                    tab,
                    tab_active,
                    pane,
                    agent,
                } => {
                    let row_h = agent_row_height(agent, self.metrics);
                    if y + row_h > bottom {
                        break;
                    }
                    let row_rect = Rect::new(inner.x, y, inner.w, row_h);
                    draw_agent_row(scene, row_rect, theme, self.metrics, pane, agent);
                    hits.push(HitRect {
                        rect: local_rect(area, row_rect),
                        target: HitTarget::Pane {
                            tab: *tab,
                            active: *tab_active,
                            slot: pane.slot,
                        },
                    });
                    y += row_h + ROW_GAP;
                    idx += 1;
                }
            }
        }
        drop(rows);
        self.hits = hits;
    }

    fn damaged(&self) -> bool {
        self.damaged
    }
}

fn pane_fallback_title(pane: &PaneItem) -> String {
    if pane.title.is_empty() {
        format!("pane {}", pane.slot)
    } else {
        pane.title.clone()
    }
}

fn agent_row_height(agent: &PaneAgent, metrics: TextMetrics) -> f32 {
    let mut h = 8.0 + metrics.cell_height;
    if agent.model.is_some() || agent.context_pct.is_some() {
        h += 2.0 + metrics.cell_height;
    }
    if agent.context_pct.is_some() {
        h += 5.0;
    }
    if agent.branch.is_some() {
        h += 2.0 + metrics.cell_height;
    }
    h
}

fn draw_agent_row(
    scene: &mut Scene,
    row_rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    pane: &PaneItem,
    agent: &PaneAgent,
) {
    let state_color = theme.color(agent.state.token());
    let fill = if pane.focused {
        theme.color("widget.list.selected_bg")
    } else if agent.state == AgentState::Waiting {
        theme.color("ui.surface")
    } else {
        Color::TRANSPARENT
    };
    let border = if agent.state == AgentState::Waiting {
        Some(Border {
            width: 1.0,
            color: state_color,
        })
    } else {
        None
    };
    if fill != Color::TRANSPARENT || border.is_some() {
        scene.push(Prim::Rect {
            rect: row_rect,
            fill,
            radius: 6.0,
            border,
        });
    }

    let pad_x = 8.0;
    let pad_y = 4.0;
    let content_w = (row_rect.w - pad_x * 2.0).max(0.0);
    if content_w <= 0.0 {
        return;
    }
    let mut y = row_rect.y + pad_y;
    let font_size = metrics.font_size();

    let badge_text = agent.state.label();
    let badge_pad = (metrics.cell_width * 0.5).max(4.0);
    let badge_w = (metrics.text_width(badge_text) + badge_pad * 2.0).min(content_w);
    let badge_h = metrics.cell_height;
    let badge_rect = Rect::new(
        row_rect.x + row_rect.w - pad_x - badge_w,
        y,
        badge_w,
        badge_h,
    );
    scene.push(Prim::Rect {
        rect: badge_rect,
        fill: theme.color("widget.badge.bg"),
        radius: badge_h * 0.5,
        border: Some(Border {
            width: 1.0,
            color: state_color,
        }),
    });
    let fitted_badge = truncate_ellipsis(
        badge_text,
        (badge_w - badge_pad * 2.0).max(0.0),
        metrics.cell_width,
    );
    if !fitted_badge.is_empty() {
        scene.text(
            Point::new(badge_rect.x + badge_pad, y),
            fitted_badge,
            TextStyle {
                family: None,
                size: font_size,
                weight: Weight::Medium,
                italic: false,
                color: state_color,
            },
        );
    }

    let head = match (&agent.agent, &agent.account) {
        (Some(a), Some(acc)) => format!("{a} · {acc}"),
        (Some(a), None) => a.clone(),
        (None, Some(acc)) => acc.clone(),
        (None, None) => pane_fallback_title(pane),
    };
    let head_w = (badge_rect.x - (row_rect.x + pad_x) - 6.0).max(0.0);
    let fitted_head = truncate_ellipsis(&head, head_w, metrics.cell_width);
    if !fitted_head.is_empty() {
        let head_color = theme.color(if pane.focused {
            "widget.list.selected_fg"
        } else {
            "sidebar.fg"
        });
        scene.text(
            Point::new(row_rect.x + pad_x, y),
            fitted_head,
            TextStyle {
                family: None,
                size: font_size,
                weight: if pane.focused || agent.state == AgentState::Waiting {
                    Weight::Bold
                } else {
                    Weight::Medium
                },
                italic: false,
                color: head_color,
            },
        );
    }
    y += metrics.cell_height;

    let muted = theme.color("sidebar.muted");
    if agent.model.is_some() || agent.context_pct.is_some() {
        y += 2.0;
        let model_w = if let Some(pct) = agent.context_pct {
            let pct_text = format!("{}%", pct.round() as u32);
            let pct_w = metrics.text_width(&pct_text).min(content_w);
            let fitted_pct = truncate_ellipsis(&pct_text, content_w, metrics.cell_width);
            if !fitted_pct.is_empty() {
                scene.text(
                    Point::new(row_rect.x + row_rect.w - pad_x - pct_w, y),
                    fitted_pct,
                    TextStyle {
                        family: None,
                        size: font_size,
                        weight: Weight::Medium,
                        italic: false,
                        color: muted,
                    },
                );
            }
            (content_w - pct_w - 6.0).max(0.0)
        } else {
            content_w
        };
        if let Some(model) = &agent.model {
            let fitted_model = truncate_ellipsis(model, model_w, metrics.cell_width);
            if !fitted_model.is_empty() {
                scene.text(
                    Point::new(row_rect.x + pad_x, y),
                    fitted_model,
                    TextStyle {
                        family: None,
                        size: font_size,
                        weight: Weight::Regular,
                        italic: false,
                        color: muted,
                    },
                );
            }
        }
        y += metrics.cell_height;
        if let Some(pct) = agent.context_pct {
            y += 2.0;
            scene.rect(
                Rect::new(row_rect.x + pad_x, y, content_w, 3.0),
                theme.color("widget.bar.track"),
            );
            let fill_w = content_w * (pct.clamp(0.0, 100.0) / 100.0);
            if fill_w > 0.0 {
                scene.rect(Rect::new(row_rect.x + pad_x, y, fill_w, 3.0), state_color);
            }
            y += 3.0;
        }
    }

    if let Some(branch) = &agent.branch {
        y += 2.0;
        let fitted_branch = truncate_ellipsis(branch, content_w, metrics.cell_width);
        if !fitted_branch.is_empty() {
            scene.text(
                Point::new(row_rect.x + pad_x, y),
                fitted_branch,
                TextStyle {
                    family: None,
                    size: font_size,
                    weight: Weight::Regular,
                    italic: false,
                    color: muted,
                },
            );
        }
    }
}

fn non_empty_text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_agents(payload: &Value) -> AgentsState {
    let mut panes = BTreeMap::new();
    if let Some(map) = payload.get("panes").and_then(Value::as_object) {
        for (slot_str, value) in map {
            let Ok(slot) = slot_str.parse::<u64>() else {
                continue;
            };
            let Some(state) = value
                .get("state")
                .and_then(Value::as_str)
                .and_then(AgentState::from_str)
            else {
                continue;
            };
            let since = value.get("since").and_then(Value::as_u64).unwrap_or(0);
            let context_pct = value
                .get("context_pct")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
                .map(|v| v as f32);
            panes.insert(
                slot,
                PaneAgent {
                    state,
                    since,
                    agent: non_empty_text(value, "agent"),
                    account: non_empty_text(value, "account"),
                    model: non_empty_text(value, "model"),
                    context_pct,
                    branch: non_empty_text(value, "branch"),
                },
            );
        }
    }
    let waiting = payload
        .get("waiting")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    AgentsState { panes, waiting }
}

fn local_rect(origin: Rect, rect: Rect) -> Rect {
    Rect::new(rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
}

fn metrics_from_config(config: &Value) -> TextMetrics {
    let dim = |key, default| {
        config
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v as f32)
            .unwrap_or(default)
    };
    TextMetrics::new(dim("cell_width", 8.0), dim("cell_height", 16.0))
}

fn parse_tabs(payload: &Value) -> Vec<TabGroup> {
    let Some(tabs) = payload.get("tabs").and_then(Value::as_array) else {
        return Vec::new();
    };
    tabs.iter()
        .map(|tab| {
            let title = tab
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let active = tab.get("active").and_then(Value::as_bool).unwrap_or(false);
            let panes = tab
                .get("panes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|pane| {
                            let slot = pane.get("slot").and_then(Value::as_u64)?;
                            let kind = pane
                                .get("kind")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let title = pane
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let focused = pane
                                .get("focused")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            Some(PaneItem {
                                slot,
                                kind,
                                title,
                                focused,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            TabGroup {
                title,
                active,
                panes,
            }
        })
        .collect()
}
