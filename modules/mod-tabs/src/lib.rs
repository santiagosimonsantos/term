use std::collections::HashMap;

use serde_json::Value;
use term_core::{
    Command, Component, Ctx, Event, Handled, Module, ModuleRegistry, MouseButton, MouseEvent,
    MouseKind, Point, Rect, Scene, TextStyle, Theme, ThemeValue, TokenDecl, Weight,
};
use term_widgets::{Button, TextMetrics, draw_tab_strip, register_tokens, truncate_ellipsis};

const TABS_TOKENS: &[TokenDecl] = &[
    TokenDecl {
        name: "tabs.active",
        fallback: Some("ui.tab.active"),
    },
    TokenDecl {
        name: "tabs.idle",
        fallback: Some("ui.tab.idle"),
    },
    TokenDecl {
        name: "tabs.fg",
        fallback: Some("ui.tab.fg"),
    },
];
const TAB_GAP: f32 = 4.0;

#[derive(Default)]
pub struct TabsModule;

impl Module for TabsModule {
    fn name(&self) -> &'static str {
        "tabs"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("tabs");
        reg.subscribe("layout.changed");
        for token in TABS_TOKENS {
            reg.token(token.name, token.fallback);
        }
        register_tokens(reg);
    }

    fn create(&mut self, kind: &str, config: &Value, _: &mut Ctx) -> Option<Box<dyn Component>> {
        (kind == "tabs").then(|| {
            Box::new(TabStrip {
                hide_single: config
                    .get("hide_single")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                metrics: TextMetrics::new(
                    config_dimension(config, "cell_width", 8.0),
                    config_dimension(config, "cell_height", 16.0),
                ),
                ..TabStrip::default()
            }) as Box<dyn Component>
        })
    }

    fn command(&mut self, cmd: &Command, _: &mut Ctx) -> Result<(), String> {
        Err(format!("unknown tabs command: {}", cmd.name))
    }
}

struct TabStrip {
    hide_single: bool,
    metrics: TextMetrics,
    tabs: Vec<Tab>,
    hits: Vec<Hit>,
    damaged: bool,
}

impl Default for TabStrip {
    fn default() -> Self {
        Self {
            hide_single: false,
            metrics: TextMetrics::new(8.0, 16.0),
            tabs: Vec::new(),
            hits: Vec::new(),
            damaged: true,
        }
    }
}

#[derive(PartialEq, Eq)]
struct Tab {
    title: String,
    active: bool,
}

#[derive(Clone, Copy)]
struct Hit {
    rect: Rect,
    close_x: f32,
    close_width: f32,
}

impl Component for TabStrip {
    fn on_event(&mut self, event: &Event, cx: &mut Ctx) -> Handled {
        match event {
            Event::Bus(ev) if ev.name == "layout.changed" => {
                let tabs = parse_tabs(&ev.payload);
                if self.tabs != tabs {
                    self.tabs = tabs;
                    self.damaged = true;
                }
                Handled::Yes
            }
            Event::Mouse(mouse) if matches!(mouse.kind, MouseKind::Down(_)) => {
                self.click(*mouse, cx)
            }
            _ => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        self.hits.clear();
        self.damaged = false;
        if self.hide_single && self.tabs.len() <= 1 {
            return;
        }
        let count = self.tabs.len() + 1;
        let button_width =
            ((area.w - TAB_GAP * count.saturating_sub(1) as f32) / count.max(1) as f32).floor();
        let metrics = self.metrics;
        let pad = (metrics.cell_width * 0.75).min(button_width * 0.25);
        let close_width = metrics.cell_width.min(button_width.max(0.0));
        let mut labels: Vec<String> = self
            .tabs
            .iter()
            .map(|tab| {
                truncate_ellipsis(
                    &tab.title,
                    (button_width - pad * 2.0 - close_width).max(0.0),
                    metrics.cell_width,
                )
            })
            .collect();
        labels.push("+".into());
        let buttons: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, label)| Button {
                label,
                active: self.tabs.get(i).is_some_and(|tab| tab.active),
                focused: false,
            })
            .collect();
        let widget_theme = button_theme(theme);
        let hits = draw_tab_strip(scene, area, &widget_theme, metrics, &buttons);
        self.hits = hits
            .into_iter()
            .map(|(rect, index)| Hit {
                rect: Rect::new(rect.x - area.x, rect.y - area.y, rect.w, rect.h),
                close_x: rect.x + rect.w - area.x - close_width,
                close_width: if index < self.tabs.len() && close_width >= metrics.cell_width {
                    close_width
                } else {
                    0.0
                },
            })
            .collect();
        let fg = theme.color("tabs.fg");
        for hit in self.hits.iter().take(self.tabs.len()) {
            if hit.close_width > 0.0 {
                scene.text(
                    Point::new(
                        area.x + hit.close_x,
                        area.y + ((area.h - metrics.cell_height) * 0.5).max(0.0),
                    ),
                    "×",
                    TextStyle {
                        family: None,
                        size: metrics.font_size(),
                        weight: Weight::Regular,
                        italic: false,
                        color: fg,
                    },
                );
            }
        }
    }

    fn damaged(&self) -> bool {
        self.damaged
    }
}

impl TabStrip {
    fn click(&self, mouse: MouseEvent, cx: &mut Ctx) -> Handled {
        let (middle, left) = match mouse.kind {
            MouseKind::Down(MouseButton::Middle) => (true, false),
            MouseKind::Down(MouseButton::Left) => (false, true),
            _ => return Handled::No,
        };
        let Some((index, hit)) = self.hits.iter().enumerate().find(|(_, hit)| {
            mouse.pos.x >= hit.rect.x
                && mouse.pos.y >= hit.rect.y
                && mouse.pos.x < hit.rect.x + hit.rect.w
                && mouse.pos.y < hit.rect.y + hit.rect.h
        }) else {
            return Handled::No;
        };
        if index == self.tabs.len() {
            cx.run(Command::parse("tab.new").unwrap());
            return Handled::Yes;
        }
        cx.run(Command::parse(&format!("tab.select {}", index + 1)).unwrap());
        let close_hit = mouse.pos.x >= hit.close_x && mouse.pos.x < hit.close_x + hit.close_width;
        if middle || (left && close_hit) {
            cx.run(Command::parse("pane.close").unwrap());
        }
        Handled::Yes
    }
}

fn parse_tabs(payload: &Value) -> Vec<Tab> {
    payload
        .get("tabs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, tab)| {
            let panes = tab.get("panes").and_then(Value::as_array);
            let active_pane =
                panes.and_then(|panes| panes.iter().find(|pane| pane["focused"] == true));
            let title = tab
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.is_empty())
                .or_else(|| {
                    active_pane
                        .and_then(|pane| pane["title"].as_str())
                        .filter(|title| !title.is_empty())
                })
                .or_else(|| {
                    active_pane
                        .and_then(|pane| pane["kind"].as_str())
                        .filter(|kind| !kind.is_empty())
                })
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Tab {}", i + 1));
            Tab {
                title,
                active: tab.get("active").and_then(Value::as_bool).unwrap_or(false),
            }
        })
        .collect()
}

fn button_theme(theme: &Theme) -> Theme {
    let values = HashMap::from([
        (
            "widget.button.bg".into(),
            ThemeValue::Color(theme.color("tabs.idle")),
        ),
        (
            "widget.button.fg".into(),
            ThemeValue::Color(theme.color("tabs.fg")),
        ),
        (
            "widget.button.active_bg".into(),
            ThemeValue::Color(theme.color("tabs.active")),
        ),
        (
            "widget.button.active_fg".into(),
            ThemeValue::Color(theme.color("tabs.fg")),
        ),
        (
            "widget.button.border".into(),
            ThemeValue::Color(theme.color("ui.border.idle")),
        ),
        (
            "widget.button.focus".into(),
            ThemeValue::Color(theme.color("ui.border.focus")),
        ),
    ]);
    Theme::new(values, term_widgets::TOKENS)
}

fn config_dimension(config: &Value, key: &str, default: f32) -> f32 {
    config
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value as f32)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests;
