use serde_json::Value;
use term_core::{
    Command, Component, Ctx, Event, Handled, Module, ModuleRegistry, MouseButton, MouseEvent,
    MouseKind, Point, Prim, Rect, Scene, ScrollUnit, TextStyle, Theme, ThemeValue, Weight,
};
use term_widgets::{
    ListItem, SelectList, TextMetrics, draw_list, register_tokens, truncate_ellipsis,
};

const PAD: f32 = 8.0;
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
        register_tokens(reg);
        reg.token("sidebar.bg", Some("ui.sidebar.bg"));
        reg.token("sidebar.fg", Some("ui.sidebar.fg"));
        reg.token("sidebar.muted", Some("ui.muted"));
        reg.token("sidebar.border", Some("ui.border.idle"));
        reg.token("sidebar.opacity", Some("ui.sidebar.opacity"));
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

pub struct Sidebar {
    metrics: TextMetrics,
    tabs: Vec<TabGroup>,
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
            hits: Vec::new(),
            scroll: 0,
            scroll_remainder: 0.0,
            damaged: true,
        }
    }

    fn total_rows(&self) -> usize {
        self.tabs.iter().map(|t| 1 + t.panes.len()).sum()
    }

    fn max_scroll(&self) -> usize {
        self.total_rows().saturating_sub(1)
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
        let mut skip = self.scroll;

        for (tab_idx, tab) in self.tabs.iter().enumerate() {
            let tab_num = tab_idx + 1;
            if skip > 0 {
                skip -= 1;
            } else {
                if y + header_h > bottom {
                    break;
                }
                let raw = if tab.title.is_empty() {
                    format!("Tab {tab_num}")
                } else {
                    format!("{tab_num} · {}", tab.title)
                };
                let label = truncate_ellipsis(&raw, inner.w, self.metrics.cell_width);
                if !label.is_empty() {
                    let color = theme.color(if tab.active {
                        "sidebar.fg"
                    } else {
                        "sidebar.muted"
                    });
                    scene.text(
                        Point::new(inner.x, y + 2.0),
                        label,
                        TextStyle {
                            family: None,
                            size: self.metrics.font_size(),
                            weight: if tab.active {
                                Weight::Bold
                            } else {
                                Weight::Regular
                            },
                            italic: false,
                            color,
                        },
                    );
                }
                self.hits.push(HitRect {
                    rect: local_rect(area, Rect::new(inner.x, y, inner.w, header_h)),
                    target: HitTarget::Tab {
                        tab: tab_num,
                        active: tab.active,
                    },
                });
                y += header_h;
            }

            if tab.panes.is_empty() {
                y += 4.0;
                continue;
            }
            if skip >= tab.panes.len() {
                skip -= tab.panes.len();
                continue;
            }
            let pane_scroll = skip;
            skip = 0;

            let labels: Vec<String> = tab
                .panes
                .iter()
                .map(|p| {
                    if p.title.is_empty() {
                        format!("pane {}", p.slot)
                    } else {
                        p.title.clone()
                    }
                })
                .collect();
            let items: Vec<ListItem<'_>> = tab
                .panes
                .iter()
                .zip(labels.iter())
                .map(|(p, label)| ListItem {
                    label: label.as_str(),
                    detail: None,
                    badge: Some(p.kind.as_str()),
                })
                .collect();
            let selected = tab.panes.iter().position(|p| p.focused);
            let list_area = Rect::new(inner.x, y, inner.w, (bottom - y).max(0.0));
            let list_hits = draw_list(
                scene,
                list_area,
                theme,
                self.metrics,
                &SelectList {
                    items: &items,
                    selected,
                    scroll: pane_scroll,
                },
            );
            if list_hits.is_empty() {
                break;
            }
            for (rect, idx) in &list_hits {
                self.hits.push(HitRect {
                    rect: local_rect(area, *rect),
                    target: HitTarget::Pane {
                        tab: tab_num,
                        active: tab.active,
                        slot: tab.panes[*idx].slot,
                    },
                });
            }
            let last = list_hits.last().unwrap().0;
            y = last.y + last.h + TAB_GAP;
            if list_hits.len() < tab.panes.len() - pane_scroll {
                break;
            }
        }
    }

    fn damaged(&self) -> bool {
        self.damaged
    }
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
