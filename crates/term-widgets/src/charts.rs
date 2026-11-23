use term_core::{Point, Prim, Rect, Scene, Theme, Weight};

use crate::text::{TextMetrics, draw_text_fit, text_style};

const SPARKLINE_WIDTH: f32 = 2.0;
const HEATMAP_GAP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sparkline<'a> {
    pub values: &'a [f32],
}

pub fn draw_sparkline(scene: &mut Scene, area: Rect, theme: &Theme, spark: &Sparkline<'_>) {
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    scene.push(Prim::Rect {
        rect: area,
        fill: theme.color("widget.sparkline.fill"),
        radius: 4.0,
        border: None,
    });
    let finite: Vec<f32> = spark
        .values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if finite.is_empty() {
        return;
    }
    let plot = area.inset(2.0);
    if plot.w <= 0.0 || plot.h <= 0.0 {
        return;
    }
    let min = finite
        .iter()
        .copied()
        .fold(f64::INFINITY, |a, b| a.min(f64::from(b)));
    let max = finite
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, |a, b| a.max(f64::from(b)));
    let span = max - min;
    let color = theme.color("widget.sparkline.line");

    let y_for = |v: f32| {
        let norm = if span <= 0.0 {
            0.5
        } else {
            ((f64::from(v) - min) / span).clamp(0.0, 1.0) as f32
        };
        plot.y + plot.h - norm * plot.h
    };

    if finite.len() == 1 {
        let y = y_for(finite[0]);
        scene.push(Prim::Line {
            from: Point::new(plot.x, y),
            to: Point::new(plot.x + plot.w, y),
            width: SPARKLINE_WIDTH,
            color,
        });
        return;
    }

    let step = plot.w / (finite.len() - 1) as f32;
    for i in 0..(finite.len() - 1) {
        let x0 = plot.x + i as f32 * step;
        let x1 = plot.x + (i + 1) as f32 * step;
        scene.push(Prim::Line {
            from: Point::new(x0, y_for(finite[i])),
            to: Point::new(x1, y_for(finite[i + 1])),
            width: SPARKLINE_WIDTH,
            color,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarItem<'a> {
    pub label: &'a str,
    pub value: f32,
    pub max: f32,
}

pub fn draw_bars(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    bars: &[BarItem<'_>],
) {
    if bars.is_empty() || area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let row_h = (metrics.cell_height + 10.0).max(12.0);
    let track_h = 6.0f32.min(row_h * 0.35);
    let label_color = theme.color("widget.bar.label");
    let track_color = theme.color("widget.bar.track");
    let fill_color = theme.color("widget.bar.fill");

    for (idx, bar) in bars.iter().enumerate() {
        let y = area.y + idx as f32 * row_h;
        if y + row_h > area.y + area.h {
            break;
        }
        draw_text_fit(
            scene,
            Point::new(area.x, y),
            area.w,
            metrics.cell_width,
            bar.label,
            text_style(metrics.font_size(), Weight::Regular, label_color),
        );
        let track_y = y + metrics.cell_height + 2.0;
        if track_y + track_h <= area.y + area.h {
            let track = Rect::new(area.x, track_y, area.w, track_h);
            scene.push(Prim::Rect {
                rect: track,
                fill: track_color,
                radius: track_h * 0.5,
                border: None,
            });
            let ratio = if bar.max > 0.0 && bar.value.is_finite() && bar.max.is_finite() {
                (bar.value / bar.max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let fill_w = (track.w * ratio).max(0.0);
            if fill_w > 0.0 {
                scene.push(Prim::Rect {
                    rect: Rect::new(track.x, track.y, fill_w, track.h),
                    fill: fill_color,
                    radius: track_h * 0.5,
                    border: None,
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heatmap<'a> {
    pub cols: usize,
    pub rows: usize,
    pub values: &'a [f32],
}

pub fn draw_heatmap(scene: &mut Scene, area: Rect, theme: &Theme, map: &Heatmap<'_>) {
    if map.cols == 0 || map.rows == 0 || area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let cell_w = ((area.w - HEATMAP_GAP * (map.cols - 1) as f32) / map.cols as f32).floor();
    let cell_h = ((area.h - HEATMAP_GAP * (map.rows - 1) as f32) / map.rows as f32).floor();
    if cell_w < 1.0 || cell_h < 1.0 {
        return;
    }
    let radius = (cell_w.min(cell_h) * 0.2).min(3.0);
    for r in 0..map.rows {
        for c in 0..map.cols {
            let v = map
                .values
                .get(r * map.cols + c)
                .copied()
                .filter(|x| x.is_finite())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let token = if v <= 0.0 {
                "widget.heatmap.empty"
            } else if v < 0.35 {
                "widget.heatmap.low"
            } else if v < 0.7 {
                "widget.heatmap.mid"
            } else {
                "widget.heatmap.high"
            };
            let rect = Rect::new(
                area.x + c as f32 * (cell_w + HEATMAP_GAP),
                area.y + r as f32 * (cell_h + HEATMAP_GAP),
                cell_w,
                cell_h,
            );
            scene.push(Prim::Rect {
                rect,
                fill: theme.color(token),
                radius,
                border: None,
            });
        }
    }
}
