use term_core::{Border, Point, Prim, Rect, Scene, Theme, Weight};

use crate::text::{TextMetrics, center_y, draw_text_fit, text_style};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card<'a> {
    pub title: Option<&'a str>,
    pub padding: f32,
    pub radius: f32,
    pub show_border: bool,
}

impl Default for Card<'_> {
    fn default() -> Self {
        Self {
            title: None,
            padding: 10.0,
            radius: 8.0,
            show_border: true,
        }
    }
}

pub fn draw_card(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    card: &Card<'_>,
) -> Rect {
    if area.w <= 0.0 || area.h <= 0.0 {
        return Rect::new(area.x, area.y, 0.0, 0.0);
    }
    let border = card.show_border.then(|| Border {
        width: 1.0,
        color: theme.color("widget.card.border"),
    });
    scene.push(Prim::Rect {
        rect: area,
        fill: theme.color("widget.card.bg"),
        radius: card.radius.max(0.0),
        border,
    });
    let mut inner = area.inset(card.padding.max(0.0));
    if let Some(title) = card.title
        && inner.h >= metrics.cell_height
        && inner.w > 0.0
    {
        draw_text_fit(
            scene,
            Point::new(inner.x, inner.y),
            inner.w,
            metrics.cell_width,
            title,
            text_style(
                metrics.font_size(),
                Weight::Medium,
                theme.color("widget.card.title"),
            ),
        );
        let step = (metrics.cell_height + 4.0).min(inner.h);
        inner.y += step;
        inner.h -= step;
    }
    inner
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BigNumber<'a> {
    pub value: &'a str,
    pub label: Option<&'a str>,
    pub delta: Option<&'a str>,
    pub accent: bool,
}

pub fn draw_big_number(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    stat: &BigNumber<'_>,
) {
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let has_sub = stat.label.is_some() || stat.delta.is_some();
    let sub_h = if has_sub { metrics.cell_height } else { 0.0 };
    let val_space = (area.h - sub_h).max(metrics.cell_height);
    let big_size = (val_space * 0.72).clamp(metrics.font_size(), 42.0);
    let big_cell_w = metrics.cell_width * (big_size / metrics.font_size());
    let val_color = theme.color(if stat.accent {
        "widget.stat.accent"
    } else {
        "widget.stat.value"
    });
    draw_text_fit(
        scene,
        Point::new(area.x, area.y),
        area.w,
        big_cell_w,
        stat.value,
        text_style(big_size, Weight::Bold, val_color),
    );

    if has_sub && area.h >= big_size + metrics.cell_height {
        let sub_y = area.y + area.h - metrics.cell_height;
        let sub_size = metrics.font_size();
        match (stat.label, stat.delta) {
            (Some(label), Some(delta)) => {
                let delta_chars = delta.chars().count() as f32 * metrics.cell_width;
                let delta_w = delta_chars.min(area.w * 0.45);
                let label_w = (area.w - delta_w - metrics.cell_width).max(0.0);
                draw_text_fit(
                    scene,
                    Point::new(area.x, sub_y),
                    label_w,
                    metrics.cell_width,
                    label,
                    text_style(sub_size, Weight::Regular, theme.color("widget.stat.label")),
                );
                let fitted_delta_w =
                    crate::text::truncate_ellipsis(delta, delta_w, metrics.cell_width)
                        .chars()
                        .count() as f32
                        * metrics.cell_width;
                draw_text_fit(
                    scene,
                    Point::new(area.x + (area.w - fitted_delta_w).max(0.0), sub_y),
                    delta_w,
                    metrics.cell_width,
                    delta,
                    text_style(sub_size, Weight::Medium, theme.color("widget.stat.accent")),
                );
            }
            (Some(label), None) => {
                draw_text_fit(
                    scene,
                    Point::new(area.x, sub_y),
                    area.w,
                    metrics.cell_width,
                    label,
                    text_style(sub_size, Weight::Regular, theme.color("widget.stat.label")),
                );
            }
            (None, Some(delta)) => {
                draw_text_fit(
                    scene,
                    Point::new(area.x, sub_y),
                    area.w,
                    metrics.cell_width,
                    delta,
                    text_style(sub_size, Weight::Medium, theme.color("widget.stat.accent")),
                );
            }
            (None, None) => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge<'a> {
    pub text: &'a str,
    pub bg_token: Option<&'a str>,
    pub fg_token: Option<&'a str>,
}

pub fn draw_badge(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    badge: &Badge<'_>,
) -> Rect {
    if area.w <= 0.0 || area.h <= 0.0 {
        return Rect::new(area.x, area.y, 0.0, 0.0);
    }
    let pad_x = (metrics.cell_width * 0.75).max(4.0);
    let ideal_w = metrics.text_width(badge.text) + pad_x * 2.0;
    let w = ideal_w.min(area.w);
    let h = (metrics.cell_height + 4.0).min(area.h);
    let pill = Rect::new(area.x, area.y + ((area.h - h) * 0.5).max(0.0), w, h);
    scene.push(Prim::Rect {
        rect: pill,
        fill: theme.color(badge.bg_token.unwrap_or("widget.badge.bg")),
        radius: h * 0.5,
        border: Some(Border {
            width: 1.0,
            color: theme.color("widget.badge.border"),
        }),
    });
    let text_w = (w - pad_x * 2.0).max(0.0);
    let text_y = center_y(pill, metrics.cell_height);
    draw_text_fit(
        scene,
        Point::new(pill.x + pad_x, text_y),
        text_w,
        metrics.cell_width,
        badge.text,
        text_style(
            metrics.font_size(),
            Weight::Medium,
            theme.color(badge.fg_token.unwrap_or("widget.badge.fg")),
        ),
    );
    pill
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Button<'a> {
    pub label: &'a str,
    pub active: bool,
    pub focused: bool,
}

pub fn draw_button(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    button: &Button<'_>,
) -> Rect {
    if area.w <= 0.0 || area.h <= 0.0 {
        return Rect::new(area.x, area.y, 0.0, 0.0);
    }
    let (bg_tok, fg_tok) = if button.active {
        ("widget.button.active_bg", "widget.button.active_fg")
    } else {
        ("widget.button.bg", "widget.button.fg")
    };
    let border_tok = if button.focused {
        "widget.button.focus"
    } else {
        "widget.button.border"
    };
    scene.push(Prim::Rect {
        rect: area,
        fill: theme.color(bg_tok),
        radius: 6.0,
        border: Some(Border {
            width: 1.0,
            color: theme.color(border_tok),
        }),
    });
    let pad_x = (metrics.cell_width * 0.75).min(area.w * 0.25);
    let max_w = (area.w - pad_x * 2.0).max(0.0);
    let text_y = center_y(area, metrics.cell_height);
    draw_text_fit(
        scene,
        Point::new(area.x + pad_x, text_y),
        max_w,
        metrics.cell_width,
        button.label,
        text_style(
            metrics.font_size(),
            if button.active {
                Weight::Bold
            } else {
                Weight::Regular
            },
            theme.color(fg_tok),
        ),
    );
    area
}

pub fn draw_tab_strip(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    tabs: &[Button<'_>],
    gap: f32,
) -> Vec<(Rect, usize)> {
    let mut hits = Vec::new();
    if tabs.is_empty() || area.w <= 0.0 || area.h <= 0.0 {
        return hits;
    }
    let gap = gap.max(0.0);
    let total_gap = gap * (tabs.len().saturating_sub(1)) as f32;
    let tab_w = ((area.w - total_gap) / tabs.len() as f32).floor();
    if tab_w <= 0.0 {
        return hits;
    }
    for (idx, tab) in tabs.iter().enumerate() {
        let x = area.x + idx as f32 * (tab_w + gap);
        let w = if idx + 1 == tabs.len() {
            (area.x + area.w - x).max(0.0)
        } else {
            tab_w
        };
        let rect = draw_button(scene, Rect::new(x, area.y, w, area.h), theme, metrics, tab);
        hits.push((rect, idx));
    }
    hits
}
