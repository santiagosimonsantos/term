use term_core::{Border, Color, Point, Prim, Rect, Scene, TextStyle, Theme, Weight};
use term_widgets::{
    Badge, BiDirBars, Button, Card, Heatmap, MiniBars, StackedSegment, TextMetrics, draw_badge,
    draw_bidir_bars, draw_card, draw_heatmap, draw_mini_bars, draw_stacked_bar, draw_tab_strip,
    truncate_ellipsis,
};

use super::aggregate::{
    Period, UsageAggregate, agent_label, format_compact, format_date_range, format_delta,
    format_duration, format_opt_compact, format_peak, format_short_date,
};
use crate::stats::Agent;

const WEEKDAY_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    Period(Period),
    Agent(Agent),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitRect {
    pub rect: Rect,
    pub target: HitTarget,
}

pub fn draw_panel(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
    period: Period,
    agent_filter: Option<Agent>,
) -> Vec<HitRect> {
    let mut hits = Vec::new();
    if area.w <= 0.0 || area.h <= 0.0 {
        return hits;
    }

    scene.clipped(area, |scene| {
        scene.rect(area, theme.color("ui.bg"));

        let pad = if area.w < 640.0 || area.h < 420.0 {
            10.0
        } else {
            16.0
        };
        let gap = if area.w < 640.0 { 8.0 } else { 12.0 };
        let inner = area.inset(pad);
        if inner.w <= 0.0 || inner.h <= 0.0 {
            return;
        }

        let header_h = (metrics.cell_height * 2.4).clamp(32.0, 48.0).min(inner.h);
        let header_rect = Rect::new(inner.x, inner.y, inner.w, header_h);
        draw_header(
            scene,
            area,
            header_rect,
            theme,
            metrics,
            agg,
            period,
            agent_filter,
            &mut hits,
        );

        let body_y = header_rect.y + header_rect.h + gap;
        let body_h = (inner.y + inner.h - body_y).max(0.0);
        if body_h < 40.0 {
            return;
        }

        let kpi_h = ((body_h - gap * 2.0) * 0.23).clamp(76.0, 148.0).min(body_h);
        let row1 = Rect::new(inner.x, body_y, inner.w, kpi_h);
        draw_kpi_row(scene, row1, gap, theme, metrics, agg);

        let rem_y = row1.y + row1.h + gap;
        let rem_h = (inner.y + inner.h - rem_y).max(0.0);
        if rem_h < 40.0 {
            return;
        }

        let charts_h = ((rem_h - gap) * 0.48).max(0.0);
        let row2 = Rect::new(inner.x, rem_y, inner.w, charts_h);
        let left_w = ((row2.w - gap) * 0.54).max(0.0);
        let right_w = (row2.w - gap - left_w).max(0.0);
        draw_tokens_by_day(
            scene,
            Rect::new(row2.x, row2.y, left_w, row2.h),
            theme,
            metrics,
            agg,
        );
        draw_when_they_work(
            scene,
            Rect::new(row2.x + left_w + gap, row2.y, right_w, row2.h),
            theme,
            metrics,
            agg,
        );

        let row3_y = row2.y + row2.h + gap;
        let row3_h = (inner.y + inner.h - row3_y).max(0.0);
        if row3_h < 32.0 {
            return;
        }
        let half_w = ((inner.w - gap) * 0.5).max(0.0);
        draw_models_card(
            scene,
            Rect::new(inner.x, row3_y, half_w, row3_h),
            theme,
            metrics,
            agg,
        );
        draw_agents_card(
            scene,
            area,
            Rect::new(
                inner.x + half_w + gap,
                row3_y,
                inner.w - half_w - gap,
                row3_h,
            ),
            theme,
            metrics,
            agg,
            agent_filter,
            &mut hits,
        );
    });

    hits
}

#[allow(clippy::too_many_arguments)]
fn draw_header(
    scene: &mut Scene,
    root: Rect,
    rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
    period: Period,
    agent_filter: Option<Agent>,
    hits: &mut Vec<HitRect>,
) {
    let esc_w = if rect.w >= 480.0 {
        (metrics.text_width("esc") + metrics.cell_width * 1.8).min(56.0)
    } else {
        0.0
    };
    let esc_gap = if esc_w > 0.0 { 8.0 } else { 0.0 };
    let strip_w = (rect.w * 0.44)
        .clamp(160.0, 290.0)
        .min((rect.w - esc_w - esc_gap).max(0.0));
    let controls_w = strip_w + esc_gap + esc_w;
    let title_max_w = (rect.w - controls_w - 12.0).max(0.0);

    let title_size = (metrics.font_size() * 1.25).min(22.0);
    draw_text_line(
        scene,
        Point::new(rect.x, rect.y),
        title_max_w,
        metrics.cell_width * (title_size / metrics.font_size()),
        "Agent usage",
        style(title_size, Weight::Bold, theme.color("ui.fg")),
    );

    let mut subtitle = format_date_range(agg.start_day, agg.end_day);
    if let Some(agent) = agent_filter {
        subtitle.push_str(" · ");
        subtitle.push_str(agent_label(agent));
    }
    let sub_y = rect.y
        + (metrics.cell_height * 1.25)
            .min(rect.h - metrics.cell_height)
            .max(0.0);
    if sub_y + metrics.cell_height <= rect.y + rect.h + 2.0 {
        draw_text_line(
            scene,
            Point::new(rect.x, sub_y),
            title_max_w,
            metrics.cell_width,
            &subtitle,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("ui.muted"),
            ),
        );
    }

    let ctrl_h = (metrics.cell_height + 10.0).min(rect.h);
    let ctrl_y = rect.y + ((rect.h - ctrl_h) * 0.5).max(0.0);
    let strip_x = rect.x + rect.w - controls_w;
    if strip_w > 40.0 {
        let tabs: Vec<Button<'_>> = Period::ALL
            .iter()
            .map(|&p| Button {
                label: p.label(),
                active: p == period,
                focused: p == period,
            })
            .collect();
        let tab_hits = draw_tab_strip(
            scene,
            Rect::new(strip_x, ctrl_y, strip_w, ctrl_h),
            theme,
            metrics,
            &tabs,
        );
        for (hit_rect, idx) in tab_hits {
            if let Some(&p) = Period::ALL.get(idx) {
                hits.push(HitRect {
                    rect: to_local(root, hit_rect),
                    target: HitTarget::Period(p),
                });
            }
        }
    }

    if esc_w > 0.0 {
        draw_badge(
            scene,
            Rect::new(strip_x + strip_w + esc_gap, ctrl_y, esc_w, ctrl_h),
            theme,
            metrics,
            &Badge { text: "esc" },
        );
    }
}

fn draw_kpi_row(
    scene: &mut Scene,
    row: Rect,
    gap: f32,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
) {
    let card_w = ((row.w - gap * 3.0) / 4.0).max(0.0);
    if card_w < 24.0 {
        return;
    }

    let in_val = format_opt_compact(agg.input);
    let in_sub = agg
        .cache_pct
        .map_or_else(|| "—".into(), |p| format!("{p}% from cache"));

    let out_val = format_opt_compact(agg.output);
    let out_sub = match agg.output {
        Some(o) if agg.turns > 0 => format!("{} per turn", format_compact(o / agg.turns)),
        _ => "—".into(),
    };

    let tasks_val = format_compact(agg.tasks);
    let tasks_sub = format!("{} turns", format_compact(agg.turns));

    let time_val = format_duration(agg.agent_secs);
    let time_sub = format!("{} active days", agg.active_days);

    struct KpiSpec<'a> {
        title: &'a str,
        value: &'a str,
        delta: Option<i32>,
        sub: &'a str,
        series: &'a [f32],
        bar_tok: &'a str,
    }

    let specs = [
        KpiSpec {
            title: "INPUT TOKENS",
            value: &in_val,
            delta: agg.input_delta,
            sub: &in_sub,
            series: &agg.daily_input,
            bar_tok: "chart.input",
        },
        KpiSpec {
            title: "OUTPUT TOKENS",
            value: &out_val,
            delta: agg.output_delta,
            sub: &out_sub,
            series: &agg.daily_output,
            bar_tok: "chart.output",
        },
        KpiSpec {
            title: "TASKS",
            value: &tasks_val,
            delta: agg.tasks_delta,
            sub: &tasks_sub,
            series: &agg.daily_tasks,
            bar_tok: "usage.ok",
        },
        KpiSpec {
            title: "AGENT TIME",
            value: &time_val,
            delta: agg.agent_secs_delta,
            sub: &time_sub,
            series: &agg.daily_secs,
            bar_tok: "ui.accent",
        },
    ];

    for (idx, spec) in specs.iter().enumerate() {
        let x = row.x + idx as f32 * (card_w + gap);
        let w = if idx == 3 {
            (row.x + row.w - x).max(0.0)
        } else {
            card_w
        };
        let card_rect = Rect::new(x, row.y, w, row.h);
        let inner = draw_card(
            scene,
            card_rect,
            theme,
            metrics,
            &Card {
                title: Some(spec.title),
            },
        );
        if inner.w <= 0.0 || inner.h <= 0.0 {
            continue;
        }

        let big_size = (metrics.font_size() * 1.65).clamp(metrics.font_size(), 28.0);
        let big_h = (metrics.cell_height * (big_size / metrics.font_size())).min(inner.h);
        let big_cw = metrics.cell_width * (big_size / metrics.font_size());

        let mut val_max_w = inner.w;
        if let Some(d) = spec.delta {
            let text = format_delta(d);
            let pill_w = (metrics.text_width(&text) + metrics.cell_width * 1.2).min(inner.w * 0.42);
            let pill_h = (metrics.cell_height + 2.0).min(big_h);
            let pill_x = inner.x + (inner.w - pill_w).max(0.0);
            let pill_y = inner.y + ((big_h - pill_h) * 0.5).max(0.0);
            let tone = if d >= 0 { "usage.ok" } else { "usage.over" };
            scene.push(Prim::Rect {
                rect: Rect::new(pill_x, pill_y, pill_w, pill_h),
                fill: theme.color("ui.bg"),
                radius: pill_h * 0.4,
                border: Some(Border {
                    width: 1.0,
                    color: theme.color(tone),
                }),
            });
            let pad_x = (metrics.cell_width * 0.5).min(pill_w * 0.2);
            draw_text_line(
                scene,
                Point::new(
                    pill_x + pad_x,
                    pill_y + ((pill_h - metrics.cell_height) * 0.5).max(0.0),
                ),
                (pill_w - pad_x * 2.0).max(0.0),
                metrics.cell_width,
                &text,
                style(metrics.font_size(), Weight::Medium, theme.color(tone)),
            );
            val_max_w = (inner.w - pill_w - 6.0).max(0.0);
        }

        draw_text_line(
            scene,
            Point::new(inner.x, inner.y),
            val_max_w,
            big_cw,
            spec.value,
            style(big_size, Weight::Bold, theme.color("widget.stat.value")),
        );

        let sub_y = inner.y + big_h + 2.0;
        if sub_y + metrics.cell_height <= inner.y + inner.h {
            draw_text_line(
                scene,
                Point::new(inner.x, sub_y),
                inner.w,
                metrics.cell_width,
                spec.sub,
                style(
                    metrics.font_size(),
                    Weight::Regular,
                    theme.color("widget.stat.label"),
                ),
            );
        }

        let bars_y = sub_y + metrics.cell_height + 6.0;
        let bars_h = (inner.y + inner.h - bars_y).max(0.0);
        if bars_h >= 8.0 {
            draw_mini_bars(
                scene,
                Rect::new(inner.x, bars_y, inner.w, bars_h),
                theme,
                &MiniBars {
                    values: spec.series,
                    color_token: spec.bar_tok,
                },
            );
        }
    }
}

fn draw_tokens_by_day(
    scene: &mut Scene,
    rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
) {
    let inner = draw_card(scene, rect, theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let summary = match agg.avg_tokens_per_day {
        Some(avg) => format!(
            "{} of {} days with agents · {}/day",
            agg.active_days,
            agg.total_days,
            format_compact(avg)
        ),
        None => format!("{} of {} days with agents", agg.active_days, agg.total_days),
    };
    let body = draw_card_header(scene, inner, theme, metrics, "TOKENS BY DAY", &summary);
    if body.w < 20.0 || body.h < 20.0 {
        return;
    }

    let axis_w = (metrics.cell_width * 5.5).min(body.w * 0.25);
    let x_axis_h = (metrics.cell_height + 4.0).min(body.h * 0.3);
    let plot = Rect::new(
        body.x + axis_w,
        body.y + 2.0,
        (body.w - axis_w).max(0.0),
        (body.h - x_axis_h - 4.0).max(0.0),
    );

    if plot.h >= 8.0 && plot.w >= 8.0 {
        let top_label = if agg.max_daily_input > 0 {
            format_compact(agg.max_daily_input)
        } else {
            "—".into()
        };
        let bot_label = if agg.max_daily_output > 0 {
            format_compact(agg.max_daily_output)
        } else {
            "—".into()
        };
        draw_text_line(
            scene,
            Point::new(body.x, plot.y),
            (axis_w - 4.0).max(0.0),
            metrics.cell_width,
            &top_label,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("ui.muted"),
            ),
        );
        let bot_y = (plot.y + plot.h - metrics.cell_height).max(plot.y);
        draw_text_line(
            scene,
            Point::new(body.x, bot_y),
            (axis_w - 4.0).max(0.0),
            metrics.cell_width,
            &bot_label,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("chart.output"),
            ),
        );
        draw_bidir_bars(
            scene,
            plot,
            theme,
            &BiDirBars {
                up: &agg.daily_input,
                down: &agg.daily_output,
            },
        );
    }

    let label_y = body.y + body.h - metrics.cell_height;
    if label_y >= plot.y + plot.h && plot.w >= 40.0 {
        let start_s = format_short_date(agg.start_day);
        let mid_s = format_short_date(agg.start_day + (agg.end_day - agg.start_day) / 2);
        let muted = style(
            metrics.font_size(),
            Weight::Regular,
            theme.color("ui.muted"),
        );
        let start_w = metrics.text_width(&start_s);
        let end_w = metrics.text_width("today");
        if plot.w >= start_w + end_w + 8.0 {
            draw_text_line(
                scene,
                Point::new(plot.x, label_y),
                start_w,
                metrics.cell_width,
                &start_s,
                muted.clone(),
            );
            let mid_w = metrics.text_width(&mid_s);
            let mid_x = plot.x + (plot.w - mid_w) * 0.5;
            if mid_x > plot.x + start_w + 8.0 && mid_x + mid_w + 8.0 < plot.x + plot.w - end_w {
                draw_text_line(
                    scene,
                    Point::new(mid_x, label_y),
                    mid_w,
                    metrics.cell_width,
                    &mid_s,
                    muted.clone(),
                );
            }
        }
        draw_text_line(
            scene,
            Point::new((plot.x + plot.w - end_w).max(plot.x), label_y),
            end_w,
            metrics.cell_width,
            "today",
            muted,
        );
    }
}

fn draw_when_they_work(
    scene: &mut Scene,
    rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
) {
    let inner = draw_card(scene, rect, theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let peak_text = format_peak(agg.peak_slot);
    let body = draw_card_header(scene, inner, theme, metrics, "WHEN THEY WORK", &peak_text);
    if body.w < 24.0 || body.h < 24.0 {
        return;
    }

    let day_col_w = (metrics.cell_width * 2.2).min(body.w * 0.15);
    let footer_h = (metrics.cell_height + 4.0).min(body.h * 0.3);
    let grid = Rect::new(
        body.x + day_col_w,
        body.y + 2.0,
        (body.w - day_col_w).max(0.0),
        (body.h - footer_h - 4.0).max(0.0),
    );

    if grid.w >= 24.0 && grid.h >= 14.0 {
        draw_heatmap(
            scene,
            grid,
            theme,
            &Heatmap {
                cols: 24,
                rows: 7,
                values: &agg.heatmap,
            },
        );

        let cell_h = ((grid.h - 4.0 * 6.0) / 7.0).floor().max(1.0);
        let muted = style(
            metrics.font_size(),
            Weight::Regular,
            theme.color("ui.muted"),
        );
        for (r, letter) in WEEKDAY_LETTERS.iter().enumerate() {
            let y = grid.y
                + r as f32 * (cell_h + 4.0)
                + ((cell_h - metrics.cell_height) * 0.5).max(0.0);
            if y + metrics.cell_height <= grid.y + grid.h + 4.0 {
                draw_text_line(
                    scene,
                    Point::new(body.x, y),
                    day_col_w,
                    metrics.cell_width,
                    letter,
                    muted.clone(),
                );
            }
        }
    }

    let foot_y = body.y + body.h - metrics.cell_height;
    if foot_y >= grid.y + grid.h && grid.w >= 48.0 {
        let muted = style(
            metrics.font_size(),
            Weight::Regular,
            theme.color("ui.muted"),
        );
        for hour in [0usize, 6, 12, 18] {
            let x = grid.x + (hour as f32 / 24.0) * grid.w;
            let label = hour.to_string();
            draw_text_line(
                scene,
                Point::new(x, foot_y),
                metrics.cell_width * 3.0,
                metrics.cell_width,
                &label,
                muted.clone(),
            );
        }

        let sq = 8.0f32.min(metrics.cell_height * 0.65);
        let legend_w = metrics.text_width("less") + metrics.text_width("more") + sq * 4.0 + 22.0;
        if grid.w > legend_w + metrics.cell_width * 10.0 {
            let mut lx = grid.x + grid.w - legend_w;
            draw_text_line(
                scene,
                Point::new(lx, foot_y),
                metrics.text_width("less"),
                metrics.cell_width,
                "less",
                muted.clone(),
            );
            lx += metrics.text_width("less") + 5.0;
            let sy = foot_y + ((metrics.cell_height - sq) * 0.5).max(0.0);
            for tok in [
                "widget.heatmap.empty",
                "widget.heatmap.low",
                "widget.heatmap.mid",
                "widget.heatmap.high",
            ] {
                scene.push(Prim::Rect {
                    rect: Rect::new(lx, sy, sq, sq),
                    fill: theme.color(tok),
                    radius: 2.0,
                    border: None,
                });
                lx += sq + 3.0;
            }
            lx += 2.0;
            draw_text_line(
                scene,
                Point::new(lx, foot_y),
                metrics.text_width("more"),
                metrics.cell_width,
                "more",
                muted,
            );
        }
    }
}

fn draw_models_card(
    scene: &mut Scene,
    rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
) {
    let inner = draw_card(scene, rect, theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let count_text = format!("{} models", agg.total_models);
    let body = draw_card_header(scene, inner, theme, metrics, "MODELS", &count_text);
    if body.w < 40.0 || body.h < 24.0 {
        return;
    }

    let mut y = body.y + 2.0;
    let bar_h = 8.0f32.min(body.h * 0.15);
    let segments: Vec<StackedSegment<'_>> = agg
        .providers
        .iter()
        .map(|p| StackedSegment {
            value: p.weight,
            color_token: p.provider.token(),
        })
        .collect();
    draw_stacked_bar(scene, Rect::new(body.x, y, body.w, bar_h), theme, &segments);
    y += bar_h + 6.0;

    if y + metrics.cell_height <= body.y + body.h && !agg.providers.is_empty() {
        let mut lx = body.x;
        let dot_sz = 6.0;
        let dot_y = y + ((metrics.cell_height - dot_sz) * 0.5).max(0.0);
        for p in &agg.providers {
            let label = format!("{} {}%", p.provider.label(), p.pct);
            let need = dot_sz + 5.0 + metrics.text_width(&label) + 12.0;
            if lx + need > body.x + body.w + 8.0 && lx > body.x {
                break;
            }
            scene.push(Prim::Rect {
                rect: Rect::new(lx, dot_y, dot_sz, dot_sz),
                fill: theme.color(p.provider.token()),
                radius: dot_sz * 0.5,
                border: None,
            });
            lx += dot_sz + 5.0;
            draw_text_line(
                scene,
                Point::new(lx, y),
                (body.x + body.w - lx).max(0.0),
                metrics.cell_width,
                &label,
                style(
                    metrics.font_size(),
                    Weight::Regular,
                    theme.color("ui.muted"),
                ),
            );
            lx += metrics.text_width(&label) + 12.0;
        }
        y += metrics.cell_height + 6.0;
    }

    let num_col_w = (metrics.cell_width * 7.5).min(body.w * 0.19);
    let name_w = (body.w - num_col_w * 3.0).max(0.0);
    if y + metrics.cell_height <= body.y + body.h {
        let hdr = style(
            metrics.font_size(),
            Weight::Medium,
            theme.color("widget.table.header"),
        );
        draw_right_aligned(
            scene,
            body.x + name_w,
            y,
            num_col_w,
            metrics,
            "input",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w,
            y,
            num_col_w,
            metrics,
            "output",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w * 2.0,
            y,
            num_col_w,
            metrics,
            "tasks",
            hdr,
        );
        y += metrics.cell_height + 2.0;
        scene.push(Prim::Line {
            from: Point::new(body.x, y),
            to: Point::new(body.x + body.w, y),
            width: 1.0,
            color: theme.color("widget.table.divider"),
        });
        y += 4.0;
    }

    let row_h = (metrics.cell_height + 6.0).max(16.0);
    let max_weight = agg.models.iter().map(|m| m.weight).max().unwrap_or(0);
    for m in &agg.models {
        if y + row_h > body.y + body.h + 1.0 {
            break;
        }
        let ratio = if max_weight > 0 && !m.is_more {
            (m.weight as f32 / max_weight as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if ratio > 0.0 && name_w > 12.0 {
            let fill_w = (name_w * ratio).max(4.0);
            scene.push(Prim::Rect {
                rect: Rect::new(body.x, y + 1.0, fill_w, row_h - 3.0),
                fill: theme.color("ui.bg"),
                radius: 3.0,
                border: None,
            });
        }
        let ty = y + ((row_h - metrics.cell_height) * 0.5).max(0.0);
        let dot_sz = 6.0;
        let mut nx = body.x + 2.0;
        if !m.is_more && name_w > 16.0 {
            scene.push(Prim::Rect {
                rect: Rect::new(nx, y + ((row_h - dot_sz) * 0.5).max(0.0), dot_sz, dot_sz),
                fill: theme.color(m.provider.token()),
                radius: dot_sz * 0.5,
                border: None,
            });
            nx += dot_sz + 6.0;
        }
        let fg_tok = if m.is_more {
            "ui.muted"
        } else {
            "widget.table.fg"
        };
        let row_style = style(metrics.font_size(), Weight::Regular, theme.color(fg_tok));
        draw_text_line(
            scene,
            Point::new(nx, ty),
            (body.x + name_w - nx - 4.0).max(0.0),
            metrics.cell_width,
            &m.name,
            row_style.clone(),
        );
        let in_s = format_opt_compact(m.input);
        let out_s = format_opt_compact(m.output);
        let tasks_s = format_compact(m.tasks);
        draw_right_aligned(
            scene,
            body.x + name_w,
            ty,
            num_col_w,
            metrics,
            &in_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w,
            ty,
            num_col_w,
            metrics,
            &out_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w * 2.0,
            ty,
            num_col_w,
            metrics,
            &tasks_s,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("ui.muted"),
            ),
        );
        y += row_h;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_agents_card(
    scene: &mut Scene,
    root: Rect,
    rect: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    agg: &UsageAggregate,
    agent_filter: Option<Agent>,
    hits: &mut Vec<HitRect>,
) {
    let inner = draw_card(scene, rect, theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let hint = if agent_filter.is_some() {
        "click again to show all"
    } else {
        "click one to see only its usage"
    };
    let body = draw_card_header(scene, inner, theme, metrics, "AGENTS", hint);
    if body.w < 40.0 || body.h < 24.0 {
        return;
    }

    let mut y = body.y + 2.0;
    let num_col_w = (metrics.cell_width * 7.5).min(body.w * 0.2);
    let name_w = (body.w - num_col_w * 3.0).max(0.0);

    if y + metrics.cell_height <= body.y + body.h {
        let hdr = style(
            metrics.font_size(),
            Weight::Medium,
            theme.color("widget.table.header"),
        );
        draw_right_aligned(
            scene,
            body.x + name_w,
            y,
            num_col_w,
            metrics,
            "input",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w,
            y,
            num_col_w,
            metrics,
            "output",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w * 2.0,
            y,
            num_col_w,
            metrics,
            "time",
            hdr,
        );
        y += metrics.cell_height + 2.0;
        scene.push(Prim::Line {
            from: Point::new(body.x, y),
            to: Point::new(body.x + body.w, y),
            width: 1.0,
            color: theme.color("widget.table.divider"),
        });
        y += 6.0;
    }

    let row_h = (metrics.cell_height + 10.0).max(22.0);
    for a in &agg.agents {
        if y + row_h > body.y + body.h + 1.0 {
            break;
        }
        let row_rect = Rect::new(body.x, y, body.w, row_h - 2.0);
        if a.selected {
            scene.push(Prim::Rect {
                rect: row_rect,
                fill: theme.color("widget.list.selected_bg"),
                radius: 5.0,
                border: Some(Border {
                    width: 1.0,
                    color: theme.color("ui.border.focus"),
                }),
            });
        }

        let ty = row_rect.y + ((row_rect.h - metrics.cell_height) * 0.5).max(0.0);
        let name_tok = if a.selected {
            "widget.list.selected_fg"
        } else {
            "widget.table.fg"
        };
        let dot_tok = match a.agent {
            Agent::Claude => "provider.anthropic",
            Agent::Agy => "provider.google",
            Agent::Codex => "provider.openai",
        };
        let dot_sz = 6.0;
        let nx = row_rect.x + 6.0;
        scene.push(Prim::Rect {
            rect: Rect::new(
                nx,
                row_rect.y + ((row_rect.h - dot_sz) * 0.5).max(0.0),
                dot_sz,
                dot_sz,
            ),
            fill: theme.color(dot_tok),
            radius: dot_sz * 0.5,
            border: None,
        });
        let row_style = style(
            metrics.font_size(),
            if a.selected {
                Weight::Bold
            } else {
                Weight::Regular
            },
            theme.color(name_tok),
        );
        draw_text_line(
            scene,
            Point::new(nx + dot_sz + 8.0, ty),
            (name_w - dot_sz - 16.0).max(0.0),
            metrics.cell_width,
            a.label,
            row_style.clone(),
        );

        let in_s = format_opt_compact(a.input);
        let out_s = format_opt_compact(a.output);
        let time_s = format_duration(a.agent_secs);
        draw_right_aligned(
            scene,
            body.x + name_w,
            ty,
            num_col_w,
            metrics,
            &in_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w,
            ty,
            num_col_w,
            metrics,
            &out_s,
            row_style,
        );
        draw_right_aligned(
            scene,
            body.x + name_w + num_col_w * 2.0,
            ty,
            num_col_w,
            metrics,
            &time_s,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("ui.muted"),
            ),
        );

        hits.push(HitRect {
            rect: to_local(root, row_rect),
            target: HitTarget::Agent(a.agent),
        });
        y += row_h;
    }
}

fn draw_card_header(
    scene: &mut Scene,
    inner: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    title: &str,
    right: &str,
) -> Rect {
    if inner.h < metrics.cell_height {
        return Rect::new(inner.x, inner.y, 0.0, 0.0);
    }
    let title_w = metrics.text_width(title).min(inner.w * 0.55);
    draw_text_line(
        scene,
        Point::new(inner.x, inner.y),
        title_w,
        metrics.cell_width,
        title,
        style(
            metrics.font_size(),
            Weight::Medium,
            theme.color("widget.card.title"),
        ),
    );
    let right_max = (inner.w - title_w - 8.0).max(0.0);
    if right_max > metrics.cell_width * 2.0 {
        let fitted = truncate_ellipsis(right, right_max, metrics.cell_width);
        let rw = fitted.chars().count() as f32 * metrics.cell_width;
        scene.text(
            Point::new(
                (inner.x + inner.w - rw).max(inner.x + title_w + 4.0),
                inner.y,
            ),
            fitted,
            style(
                metrics.font_size(),
                Weight::Regular,
                theme.color("ui.muted"),
            ),
        );
    }
    let step = (metrics.cell_height + 6.0).min(inner.h);
    Rect::new(inner.x, inner.y + step, inner.w, (inner.h - step).max(0.0))
}

fn draw_text_line(
    scene: &mut Scene,
    pos: Point,
    max_w: f32,
    cell_width: f32,
    text: &str,
    style: TextStyle,
) {
    let fitted = truncate_ellipsis(text, max_w, cell_width);
    if !fitted.is_empty() {
        scene.text(pos, fitted, style);
    }
}

fn draw_right_aligned(
    scene: &mut Scene,
    x: f32,
    y: f32,
    col_w: f32,
    metrics: TextMetrics,
    text: &str,
    style: TextStyle,
) {
    let fitted = truncate_ellipsis(text, (col_w - 4.0).max(0.0), metrics.cell_width);
    if !fitted.is_empty() {
        let w = fitted.chars().count() as f32 * metrics.cell_width;
        scene.text(Point::new((x + col_w - w).max(x), y), fitted, style);
    }
}

fn style(size: f32, weight: Weight, color: Color) -> TextStyle {
    TextStyle {
        family: None,
        size,
        weight,
        italic: false,
        color,
    }
}

fn to_local(root: Rect, rect: Rect) -> Rect {
    Rect::new(rect.x - root.x, rect.y - root.y, rect.w, rect.h)
}
