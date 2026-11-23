use term_core::{Point, Prim, Rect, Scene, Theme, Weight};

use crate::display::{Badge, draw_badge};
use crate::text::{TextMetrics, center_y, draw_text_fit, text_style};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Table<'a> {
    pub headers: &'a [&'a str],
    pub rows: &'a [&'a [&'a str]],
    pub weights: &'a [f32],
}

pub fn draw_table(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    table: &Table<'_>,
) -> Vec<(Rect, usize)> {
    let mut hits = Vec::new();
    let ncols = table
        .headers
        .len()
        .max(table.rows.first().map_or(0, |r| r.len()));
    if ncols == 0 || area.w <= 0.0 || area.h <= 0.0 {
        return hits;
    }

    let col_widths = distribute_columns(area.w, ncols, table.weights);
    let row_h = (metrics.cell_height + 6.0).max(10.0);
    let mut y = area.y;

    if !table.headers.is_empty() && y + row_h <= area.y + area.h {
        draw_table_row(
            scene,
            Rect::new(area.x, y, area.w, row_h),
            &col_widths,
            table.headers,
            metrics,
            Weight::Bold,
            theme.color("widget.table.header"),
        );
        y += row_h;
        if y < area.y + area.h {
            scene.push(Prim::Line {
                from: Point::new(area.x, y),
                to: Point::new(area.x + area.w, y),
                width: 1.0,
                color: theme.color("widget.table.divider"),
            });
            y += 2.0;
        }
    }

    let fg = theme.color("widget.table.fg");
    let alt_bg = theme.color("widget.table.row_alt");
    for (idx, row) in table.rows.iter().enumerate() {
        if y + row_h > area.y + area.h {
            break;
        }
        let row_rect = Rect::new(area.x, y, area.w, row_h);
        if idx % 2 == 1 {
            scene.push(Prim::Rect {
                rect: row_rect,
                fill: alt_bg,
                radius: 3.0,
                border: None,
            });
        }
        draw_table_row(
            scene,
            row_rect,
            &col_widths,
            row,
            metrics,
            Weight::Regular,
            fg,
        );
        hits.push((row_rect, idx));
        y += row_h;
    }

    hits
}

fn distribute_columns(total_w: f32, ncols: usize, weights: &[f32]) -> Vec<f32> {
    let raw: Vec<f32> = (0..ncols)
        .map(|i| weights.get(i).copied().unwrap_or(1.0).max(0.0))
        .collect();
    let sum: f32 = raw.iter().sum();
    let denom = if sum > 0.0 { sum } else { ncols as f32 };
    let mut out = Vec::with_capacity(ncols);
    let mut used = 0.0;
    for (i, &w) in raw.iter().enumerate() {
        let width = if i + 1 == ncols {
            (total_w - used).max(0.0)
        } else {
            let weight = if sum > 0.0 { w } else { 1.0 };
            (total_w * weight / denom).floor()
        };
        used += width;
        out.push(width);
    }
    out
}

fn draw_table_row(
    scene: &mut Scene,
    row_rect: Rect,
    col_widths: &[f32],
    cells: &[&str],
    metrics: TextMetrics,
    weight: Weight,
    color: term_core::Color,
) {
    let mut x = row_rect.x;
    let pad = 4.0;
    let text_y = center_y(row_rect, metrics.cell_height);
    for (i, &cw) in col_widths.iter().enumerate() {
        if let Some(cell) = cells.get(i) {
            let max_w = (cw - pad * 2.0).max(0.0);
            draw_text_fit(
                scene,
                Point::new(x + pad, text_y),
                max_w,
                metrics.cell_width,
                cell,
                text_style(metrics.font_size(), weight, color),
            );
        }
        x += cw;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListItem<'a> {
    pub label: &'a str,
    pub detail: Option<&'a str>,
    pub badge: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectList<'a> {
    pub items: &'a [ListItem<'a>],
    pub selected: Option<usize>,
    pub scroll: usize,
}

pub fn draw_list(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    list: &SelectList<'_>,
) -> Vec<(Rect, usize)> {
    let mut hits = Vec::new();
    if area.w <= 0.0 || area.h <= 0.0 {
        return hits;
    }
    let has_detail = list.items.iter().any(|i| i.detail.is_some());
    let row_h = if has_detail {
        metrics.cell_height * 2.0 + 8.0
    } else {
        metrics.cell_height + 8.0
    };
    let mut y = area.y;

    for (idx, item) in list.items.iter().enumerate().skip(list.scroll) {
        if y + row_h > area.y + area.h {
            break;
        }
        let row_rect = Rect::new(area.x, y, area.w, row_h);
        let is_selected = list.selected == Some(idx);
        if is_selected {
            scene.push(Prim::Rect {
                rect: row_rect,
                fill: theme.color("widget.list.selected_bg"),
                radius: 6.0,
                border: None,
            });
        }

        let pad_x = 8.0;
        let pad_y = 4.0;
        let mut label_w = (row_rect.w - pad_x * 2.0).max(0.0);
        if let Some(badge_txt) = item.badge {
            let badge_pad = (metrics.cell_width * 0.75).max(4.0);
            let max_badge_w =
                (row_rect.w * 0.4).min(metrics.text_width(badge_txt) + badge_pad * 2.0);
            let badge_h = (metrics.cell_height + 4.0).min((row_h - pad_y * 2.0).max(0.0));
            if max_badge_w > 0.0 && badge_h > 0.0 {
                let badge_area = Rect::new(
                    row_rect.x + row_rect.w - pad_x - max_badge_w,
                    row_rect.y + pad_y,
                    max_badge_w,
                    badge_h,
                );
                let pill = draw_badge(
                    scene,
                    badge_area,
                    theme,
                    metrics,
                    &Badge {
                        text: badge_txt,
                        bg_token: None,
                        fg_token: None,
                    },
                );
                label_w = (pill.x - (row_rect.x + pad_x) - 6.0).max(0.0);
            }
        }

        let fg = theme.color(if is_selected {
            "widget.list.selected_fg"
        } else {
            "widget.list.fg"
        });
        draw_text_fit(
            scene,
            Point::new(row_rect.x + pad_x, row_rect.y + pad_y),
            label_w,
            metrics.cell_width,
            item.label,
            text_style(
                metrics.font_size(),
                if is_selected {
                    Weight::Bold
                } else {
                    Weight::Medium
                },
                fg,
            ),
        );

        if let Some(detail) = item.detail {
            draw_text_fit(
                scene,
                Point::new(row_rect.x + pad_x, row_rect.y + pad_y + metrics.cell_height),
                (row_rect.w - pad_x * 2.0).max(0.0),
                metrics.cell_width,
                detail,
                text_style(
                    metrics.font_size(),
                    Weight::Regular,
                    theme.color("widget.list.muted"),
                ),
            );
        }

        hits.push((row_rect, idx));
        y += row_h;
    }

    hits
}
