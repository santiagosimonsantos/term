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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MiniBars<'a> {
    pub values: &'a [f32],
    pub color_token: &'a str,
}

pub fn draw_mini_bars(scene: &mut Scene, area: Rect, theme: &Theme, bars: &MiniBars<'_>) {
    if bars.values.is_empty() || area.w < 1.0 || area.h < 1.0 {
        return;
    }
    let bins = downsample_max(bars.values, (area.w.floor() as usize).max(1));
    let max = bins.iter().copied().fold(0.0f32, f32::max);
    if max <= 0.0 {
        return;
    }
    let n = bins.len();
    let gap = if n <= 1 {
        0.0
    } else if area.w / n as f32 >= 4.0 {
        2.0
    } else if area.w / n as f32 >= 2.0 {
        1.0
    } else {
        0.0
    };
    let bar_w = ((area.w - gap * (n - 1) as f32) / n as f32).max(1.0);
    let fill = theme.color(bars.color_token);
    let radius = (bar_w * 0.25).min(2.0);
    for (i, v) in bins.iter().copied().enumerate() {
        if v <= 0.0 {
            continue;
        }
        let x = area.x + i as f32 * (bar_w + gap);
        let w = bar_w.min((area.x + area.w - x).max(0.0));
        if w <= 0.0 {
            break;
        }
        let h = ((v / max).clamp(0.0, 1.0) * area.h).max(2.0f32.min(area.h));
        scene.push(Prim::Rect {
            rect: Rect::new(x, area.y + area.h - h, w, h),
            fill,
            radius,
            border: None,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiDirBars<'a> {
    pub up: &'a [f32],
    pub down: &'a [f32],
}

pub fn draw_bidir_bars(scene: &mut Scene, area: Rect, theme: &Theme, bars: &BiDirBars<'_>) {
    if area.w < 1.0 || area.h < 2.0 {
        return;
    }
    let mid_y = (area.y + area.h * 0.5).floor();
    scene.push(Prim::Line {
        from: Point::new(area.x, mid_y),
        to: Point::new(area.x + area.w, mid_y),
        width: 1.0,
        color: theme.color("widget.card.border"),
    });
    let len = bars.up.len().max(bars.down.len());
    if len == 0 {
        return;
    }
    let max_bins = (area.w.floor() as usize).max(1);
    let mut up_padded = vec![0.0f32; len];
    let mut down_padded = vec![0.0f32; len];
    for (dst, &src) in up_padded.iter_mut().zip(bars.up.iter()) {
        if src.is_finite() && src > 0.0 {
            *dst = src;
        }
    }
    for (dst, &src) in down_padded.iter_mut().zip(bars.down.iter()) {
        if src.is_finite() && src > 0.0 {
            *dst = src;
        }
    }
    let up_bins = downsample_max(&up_padded, max_bins);
    let down_bins = downsample_max(&down_padded, max_bins);
    let n = up_bins.len();
    let up_max = up_bins.iter().copied().fold(0.0f32, f32::max);
    let down_max = down_bins.iter().copied().fold(0.0f32, f32::max);
    let up_avail = (mid_y - area.y - 1.0).max(0.0);
    let down_avail = (area.y + area.h - mid_y - 1.0).max(0.0);
    let gap = if n <= 1 {
        0.0
    } else if area.w / n as f32 >= 5.0 {
        2.0
    } else if area.w / n as f32 >= 2.5 {
        1.0
    } else {
        0.0
    };
    let bar_w = ((area.w - gap * (n - 1) as f32) / n as f32).max(1.0);
    let up_color = theme.color("chart.input");
    let down_color = theme.color("chart.output");
    let radius = (bar_w * 0.2).min(2.0);
    for i in 0..n {
        let x = area.x + i as f32 * (bar_w + gap);
        let w = bar_w.min((area.x + area.w - x).max(0.0));
        if w <= 0.0 {
            break;
        }
        if up_max > 0.0 && up_avail >= 1.0 && up_bins[i] > 0.0 {
            let h = ((up_bins[i] / up_max).clamp(0.0, 1.0) * up_avail).max(2.0f32.min(up_avail));
            scene.push(Prim::Rect {
                rect: Rect::new(x, mid_y - 1.0 - h, w, h),
                fill: up_color,
                radius,
                border: None,
            });
        }
        if down_max > 0.0 && down_avail >= 1.0 && down_bins[i] > 0.0 {
            let h = ((down_bins[i] / down_max).clamp(0.0, 1.0) * down_avail)
                .max(2.0f32.min(down_avail));
            scene.push(Prim::Rect {
                rect: Rect::new(x, mid_y + 1.0, w, h),
                fill: down_color,
                radius,
                border: None,
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackedSegment<'a> {
    pub value: f32,
    pub color_token: &'a str,
}

pub fn draw_stacked_bar(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    segments: &[StackedSegment<'_>],
) {
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let positive: Vec<&StackedSegment<'_>> = segments
        .iter()
        .filter(|s| s.value.is_finite() && s.value > 0.0)
        .collect();
    let total: f32 = positive.iter().map(|s| s.value).sum();
    let radius = (area.h * 0.4).min(3.0);
    if positive.is_empty() || total <= 0.0 {
        scene.push(Prim::Rect {
            rect: area,
            fill: theme.color("widget.bar.track"),
            radius,
            border: None,
        });
        return;
    }
    let gap = if positive.len() > 1 && area.w > positive.len() as f32 * 4.0 {
        2.0
    } else {
        0.0
    };
    let usable_w = (area.w - gap * (positive.len() - 1) as f32).max(0.0);
    let mut x = area.x;
    for (idx, seg) in positive.iter().enumerate() {
        let is_last = idx + 1 == positive.len();
        let w = if is_last {
            (area.x + area.w - x).max(0.0)
        } else {
            (usable_w * (seg.value / total))
                .max(1.0)
                .min((area.x + area.w - x).max(0.0))
        };
        if w > 0.0 {
            scene.push(Prim::Rect {
                rect: Rect::new(x, area.y, w, area.h),
                fill: theme.color(seg.color_token),
                radius,
                border: None,
            });
            x += w + gap;
        }
    }
}

fn downsample_max(values: &[f32], max_bins: usize) -> Vec<f32> {
    let clean = |v: f32| if v.is_finite() && v > 0.0 { v } else { 0.0 };
    if values.len() <= max_bins {
        return values.iter().copied().map(clean).collect();
    }
    let mut out = vec![0.0f32; max_bins];
    for (i, &v) in values.iter().enumerate() {
        let bin = (i * max_bins) / values.len();
        out[bin] = out[bin].max(clean(v));
    }
    out
}
