use term_core::{Border, Color, Point, Prim, Rect, Scene, TextStyle, Theme, Weight};
use term_widgets::{
    Badge, BiDirBars, Button, Card, Heatmap, MiniBars, StackedSegment, TextMetrics, draw_badge,
    draw_bidir_bars, draw_card, draw_heatmap, draw_mini_bars, draw_stacked_bar, draw_tab_strip,
    truncate_ellipsis,
};

use super::aggregate::{
    Delta, Period, UsageAggregate, agent_label, format_compact, format_date_range, format_delta,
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

pub struct DrawCtx<'a> {
    pub root: Rect,
    pub theme: &'a Theme,
    pub metrics: TextMetrics,
    pub agg: &'a UsageAggregate,
    pub period: Period,
    pub agent_filter: Option<Agent>,
    pub loading: bool,
}

pub fn draw_panel(scene: &mut Scene, cx: &DrawCtx<'_>) -> Vec<HitRect> {
    let mut hits = Vec::new();
    let area = cx.root;
    let theme = cx.theme;
    let metrics = cx.metrics;
    let agg = cx.agg;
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
        draw_header(scene, cx, header_rect, &mut hits);

        let body_y = header_rect.y + header_rect.h + gap;
        let body_h = (inner.y + inner.h - body_y).max(0.0);
        if body_h < 40.0 {
            return;
        }

        if cx.loading {
            draw_empty_body(
                scene,
                cx,
                Rect::new(inner.x, body_y, inner.w, body_h),
                "cargando…",
            );
            return;
        }

        if agg.is_empty {
            draw_empty_body(
                scene,
                cx,
                Rect::new(inner.x, body_y, inner.w, body_h),
                "sin datos",
            );
            return;
        }

        let kpi_h = ((body_h - gap * 2.0) * 0.23).clamp(76.0, 148.0).min(body_h);
        let row1 = Rect::new(inner.x, body_y, inner.w, kpi_h);
        draw_kpi_row(scene, cx, row1, gap);

        let rem_y = row1.y + row1.h + gap;
        let rem_h = (inner.y + inner.h - rem_y).max(0.0);
        if rem_h < 40.0 {
            return;
        }

        let charts_h = ((rem_h - gap) * 0.50).max(0.0);
        let row2 = Rect::new(inner.x, rem_y, inner.w, charts_h);
        let left_w = ((row2.w - gap) * 0.54).max(0.0);
        let right_w = (row2.w - gap - left_w).max(0.0);
        draw_tokens_by_day(scene, cx, Rect::new(row2.x, row2.y, left_w, row2.h));
        draw_when_they_work(
            scene,
            cx,
            Rect::new(row2.x + left_w + gap, row2.y, right_w, row2.h),
        );

        let row3_y = row2.y + row2.h + gap;
        let row3_h = (inner.y + inner.h - row3_y).max(0.0);
        if row3_h < 32.0 {
            return;
        }
        let half_w = ((inner.w - gap) * 0.5).max(0.0);
        draw_models_card(scene, cx, Rect::new(inner.x, row3_y, half_w, row3_h));
        draw_agents_card(
            scene,
            cx,
            Rect::new(
                inner.x + half_w + gap,
                row3_y,
                inner.w - half_w - gap,
                row3_h,
            ),
            &mut hits,
        );
    });

    hits
}

fn draw_empty_body(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect, msg: &str) {
    let inner = draw_card(scene, rect, cx.theme, cx.metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h < cx.metrics.cell_height {
        return;
    }
    let w = cx.metrics.text_width(msg).min(inner.w);
    let x = inner.x + ((inner.w - w) * 0.5).max(0.0);
    let y = inner.y + ((inner.h - cx.metrics.cell_height) * 0.5).max(0.0);
    draw_text_line(
        scene,
        Point::new(x, y),
        inner.w,
        cx.metrics.cell_width,
        msg,
        style(
            cx.metrics.font_size(),
            Weight::Regular,
            cx.theme.color("ui.muted"),
        ),
    );
}

fn draw_header(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect, hits: &mut Vec<HitRect>) {
    let metrics = cx.metrics;
    let badge_pad = (metrics.cell_width * 0.75).max(4.0);
    let esc_w = if rect.w >= 480.0 {
        (metrics.text_width("esc") + badge_pad * 2.0 + 2.0).ceil()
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
    let title_scale = title_size / metrics.font_size();
    let title_h = metrics.cell_height * title_scale;
    draw_text_line(
        scene,
        Point::new(rect.x, rect.y),
        title_max_w,
        metrics.cell_width * title_scale,
        "Agent usage",
        style(title_size, Weight::Bold, cx.theme.color("ui.fg")),
    );

    let subtitle = if cx.loading {
        "cargando…".into()
    } else if cx.agg.is_empty {
        "sin datos".into()
    } else {
        let mut s = format_date_range(cx.agg.start_day, cx.agg.end_day);
        if let Some(agent) = cx.agent_filter {
            s.push_str(" · ");
            s.push_str(agent_label(agent));
        }
        s
    };
    let sub_y = rect.y + title_h + 1.0;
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
                cx.theme.color("ui.muted"),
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
                active: p == cx.period,
                focused: p == cx.period,
            })
            .collect();
        let tab_hits = draw_tab_strip(
            scene,
            Rect::new(strip_x, ctrl_y, strip_w, ctrl_h),
            cx.theme,
            metrics,
            &tabs,
        );
        for (hit_rect, idx) in tab_hits {
            if let Some(&p) = Period::ALL.get(idx) {
                hits.push(HitRect {
                    rect: to_local(cx.root, hit_rect),
                    target: HitTarget::Period(p),
                });
            }
        }
    }

    if esc_w > 0.0 {
        draw_badge(
            scene,
            Rect::new(strip_x + strip_w + esc_gap, ctrl_y, esc_w, ctrl_h),
            cx.theme,
            metrics,
            &Badge { text: "esc" },
        );
    }
}

fn draw_kpi_row(scene: &mut Scene, cx: &DrawCtx<'_>, row: Rect, gap: f32) {
    let metrics = cx.metrics;
    let agg = cx.agg;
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
        delta: Option<Delta>,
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
            bar_tok: "chart.up",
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
            cx.theme,
            metrics,
            &Card {
                title: Some(spec.title),
            },
        );
        if inner.w <= 0.0 || inner.h <= 0.0 {
            continue;
        }

        let big_size = (metrics.font_size() * 1.65).clamp(metrics.font_size(), 28.0);
        let big_scale = big_size / metrics.font_size();
        let big_h = (metrics.cell_height * big_scale).min(inner.h);
        let big_cw = metrics.cell_width * big_scale;

        let mut val_max_w = inner.w;
        if let Some(d) = spec.delta {
            let text = format_delta(d);
            let pad_x = (metrics.cell_width * 0.5).max(3.0);
            let pill_w = (metrics.text_width(&text) + pad_x * 2.0 + 1.0).min(inner.w * 0.50);
            let pill_h = (metrics.cell_height + 2.0).min(big_h);
            let pill_x = inner.x + (inner.w - pill_w).max(0.0);
            let pill_y = inner.y + ((big_h - pill_h) * 0.5).max(0.0);
            let tone = match d {
                Delta::New => "chart.up",
                Delta::Pct(v) if v >= 0 => "chart.up",
                Delta::Pct(_) => "chart.down",
            };
            scene.push(Prim::Rect {
                rect: Rect::new(pill_x, pill_y, pill_w, pill_h),
                fill: cx.theme.color("ui.bg"),
                radius: pill_h * 0.4,
                border: Some(Border {
                    width: 1.0,
                    color: cx.theme.color(tone),
                }),
            });
            let inner_pad = pad_x.min(pill_w * 0.2);
            draw_text_line(
                scene,
                Point::new(
                    pill_x + inner_pad,
                    pill_y + ((pill_h - metrics.cell_height) * 0.5).max(0.0),
                ),
                (pill_w - inner_pad * 2.0).max(0.0),
                metrics.cell_width,
                &text,
                style(metrics.font_size(), Weight::Medium, cx.theme.color(tone)),
            );
            val_max_w = (inner.w - pill_w - 6.0).max(0.0);
        }

        draw_text_line(
            scene,
            Point::new(inner.x, inner.y),
            val_max_w,
            big_cw,
            spec.value,
            style(big_size, Weight::Bold, cx.theme.color("widget.stat.value")),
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
                    cx.theme.color("widget.stat.label"),
                ),
            );
        }

        let bars_y = sub_y + metrics.cell_height + 6.0;
        let bars_h = (inner.y + inner.h - bars_y).max(0.0);
        if bars_h >= 8.0 {
            draw_mini_bars(
                scene,
                Rect::new(inner.x, bars_y, inner.w, bars_h),
                cx.theme,
                &MiniBars {
                    values: spec.series,
                    color_token: spec.bar_tok,
                },
            );
        }
    }
}

fn draw_tokens_by_day(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect) {
    let metrics = cx.metrics;
    let agg = cx.agg;
    let inner = draw_card(scene, rect, cx.theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let title = "TOKENS BY DAY";
    let avail = header_right_budget(inner.w, metrics, title);
    let summary = match agg.avg_tokens_per_day {
        Some(avg) => {
            let avg_s = format_compact(avg);
            let full = format!(
                "{} of {} days with agents · {avg_s}/day",
                agg.active_days, agg.total_days
            );
            let compact = format!("{}/{} days · {avg_s}/day", agg.active_days, agg.total_days);
            let short = format!("{avg_s}/day");
            pick_fitting(&[full, compact, short], avail, metrics)
        }
        None => {
            let full = format!("{} of {} days with agents", agg.active_days, agg.total_days);
            let compact = format!("{}/{} days", agg.active_days, agg.total_days);
            let short = format!("{}/{}d", agg.active_days, agg.total_days);
            pick_fitting(&[full, compact, short], avail, metrics)
        }
    };
    let body = draw_card_header(scene, inner, cx.theme, metrics, title, &summary);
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
                cx.theme.color("ui.muted"),
            ),
        );
        let bot_y = (plot.y + plot.h - metrics.cell_height).max(plot.y);
        if bot_y >= plot.y + metrics.cell_height + 1.0 {
            draw_text_line(
                scene,
                Point::new(body.x, bot_y),
                (axis_w - 4.0).max(0.0),
                metrics.cell_width,
                &bot_label,
                style(
                    metrics.font_size(),
                    Weight::Regular,
                    cx.theme.color("chart.output"),
                ),
            );
        }
        draw_bidir_bars(
            scene,
            plot,
            cx.theme,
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
            cx.theme.color("ui.muted"),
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

fn draw_when_they_work(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect) {
    let metrics = cx.metrics;
    let agg = cx.agg;
    let inner = draw_card(scene, rect, cx.theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let title = "WHEN THEY WORK";
    let avail = header_right_budget(inner.w, metrics, title);
    let peak_full = format_peak(agg.peak_slot);
    let peak_short = peak_full.replace("most active ", "");
    let peak_text = pick_fitting(&[peak_full, peak_short], avail, metrics);
    let body = draw_card_header(scene, inner, cx.theme, metrics, title, &peak_text);
    if body.w < 24.0 || body.h < 24.0 {
        return;
    }

    let day_col_w = (metrics.cell_width * 2.2).min(body.w * 0.15);
    let grid_w = (body.w - day_col_w).max(0.0);
    let sq = 8.0f32.min(metrics.cell_height * 0.65);
    let legend_w =
        metrics.text_width("less") + 5.0 + (sq + 3.0) * 4.0 + 2.0 + metrics.text_width("more");
    let h18_right = (18.0 / 24.0) * grid_w + metrics.text_width("18");
    let single_line_footer = grid_w >= legend_w && (grid_w - legend_w) >= h18_right + 8.0;
    let two_line_footer =
        !single_line_footer && grid_w >= legend_w && body.h >= metrics.cell_height * 2.0 + 46.0;
    let footer_h = if two_line_footer {
        metrics.cell_height * 2.0 + 4.0
    } else {
        (metrics.cell_height + 4.0).min(body.h * 0.3)
    };
    let grid = Rect::new(
        body.x + day_col_w,
        body.y + 2.0,
        grid_w,
        (body.h - footer_h - 4.0).max(0.0),
    );

    if grid.w >= 24.0 && grid.h >= 14.0 {
        draw_heatmap(
            scene,
            grid,
            cx.theme,
            &Heatmap {
                cols: 24,
                rows: 7,
                values: &agg.heatmap,
            },
        );

        let cell_h = ((grid.h - 4.0 * 6.0) / 7.0).floor().max(1.0);
        let row_step = cell_h + 4.0;
        let letter_scale = ((row_step - 1.0) / metrics.cell_height).clamp(0.55, 1.0);
        let letter_size = metrics.font_size() * letter_scale;
        let letter_h = metrics.cell_height * letter_scale;
        let letter_cw = metrics.cell_width * letter_scale;
        let muted = style(letter_size, Weight::Regular, cx.theme.color("ui.muted"));
        for (r, letter) in WEEKDAY_LETTERS.iter().enumerate() {
            let y = grid.y + r as f32 * row_step + ((cell_h - letter_h) * 0.5).max(0.0);
            if y + letter_h <= grid.y + grid.h + 4.0 {
                draw_text_line(
                    scene,
                    Point::new(body.x, y),
                    day_col_w,
                    letter_cw,
                    letter,
                    muted.clone(),
                );
            }
        }
    }

    let hours_y = if two_line_footer {
        body.y + body.h - metrics.cell_height * 2.0 - 2.0
    } else {
        body.y + body.h - metrics.cell_height
    };
    if hours_y >= grid.y + grid.h && grid.w >= 48.0 {
        let muted = style(
            metrics.font_size(),
            Weight::Regular,
            cx.theme.color("ui.muted"),
        );
        for hour in [0usize, 6, 12, 18] {
            let x = grid.x + (hour as f32 / 24.0) * grid.w;
            let label = hour.to_string();
            let lw = metrics.text_width(&label);
            if x + lw <= grid.x + grid.w + 1.0 {
                draw_text_line(
                    scene,
                    Point::new(x, hours_y),
                    lw + 1.0,
                    metrics.cell_width,
                    &label,
                    muted.clone(),
                );
            }
        }

        let legend_y = if two_line_footer {
            Some(body.y + body.h - metrics.cell_height)
        } else if single_line_footer {
            Some(hours_y)
        } else {
            None
        };
        if let Some(ly) = legend_y {
            let mut lx = grid.x + grid.w - legend_w;
            draw_text_line(
                scene,
                Point::new(lx, ly),
                metrics.text_width("less") + 1.0,
                metrics.cell_width,
                "less",
                muted.clone(),
            );
            lx += metrics.text_width("less") + 5.0;
            let sy = ly + ((metrics.cell_height - sq) * 0.5).max(0.0);
            for tok in [
                "widget.heatmap.empty",
                "widget.heatmap.low",
                "widget.heatmap.mid",
                "widget.heatmap.high",
            ] {
                scene.push(Prim::Rect {
                    rect: Rect::new(lx, sy, sq, sq),
                    fill: cx.theme.color(tok),
                    radius: 2.0,
                    border: None,
                });
                lx += sq + 3.0;
            }
            lx += 2.0;
            draw_text_line(
                scene,
                Point::new(lx, ly),
                metrics.text_width("more") + 1.0,
                metrics.cell_width,
                "more",
                muted,
            );
        }
    }
}

fn draw_models_card(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect) {
    let metrics = cx.metrics;
    let agg = cx.agg;
    let inner = draw_card(scene, rect, cx.theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let count_text = format!("{} models", agg.total_models);
    let body = draw_card_header(scene, inner, cx.theme, metrics, "MODELS", &count_text);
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
    draw_stacked_bar(
        scene,
        Rect::new(body.x, y, body.w, bar_h),
        cx.theme,
        &segments,
    );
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
                fill: cx.theme.color(p.provider.token()),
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
                    cx.theme.color("ui.muted"),
                ),
            );
            lx += metrics.text_width(&label) + 12.0;
        }
        y += metrics.cell_height + 6.0;
    }

    let num_col_w = (metrics.cell_width * 6.8).min(body.w * 0.18);
    let left_w = (body.w - num_col_w * 3.0).max(0.0);
    let (name_w, bar_x, bar_w) = split_name_and_bar(body.x, left_w);
    if y + metrics.cell_height <= body.y + body.h {
        let hdr = style(
            metrics.font_size(),
            Weight::Medium,
            cx.theme.color("widget.table.header"),
        );
        draw_right_aligned(
            scene,
            body.x + left_w,
            y,
            num_col_w,
            metrics,
            "input",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w,
            y,
            num_col_w,
            metrics,
            "output",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w * 2.0,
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
            color: cx.theme.color("widget.table.divider"),
        });
        y += 4.0;
    }

    let row_h = (metrics.cell_height + 6.0).max(16.0);
    let max_weight = agg.models.iter().map(|m| m.weight).max().unwrap_or(0);
    let pill_h = 5.0f32.min(row_h * 0.35);
    for m in &agg.models {
        if y + row_h > body.y + body.h + 1.0 {
            break;
        }
        let ty = y + ((row_h - metrics.cell_height) * 0.5).max(0.0);
        let dot_sz = 6.0;
        let mut nx = body.x + 2.0;
        if !m.is_more && name_w > 16.0 {
            scene.push(Prim::Rect {
                rect: Rect::new(nx, y + ((row_h - dot_sz) * 0.5).max(0.0), dot_sz, dot_sz),
                fill: cx.theme.color(m.provider.token()),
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
        let row_style = style(metrics.font_size(), Weight::Regular, cx.theme.color(fg_tok));
        draw_text_line(
            scene,
            Point::new(nx, ty),
            (body.x + name_w - nx - 4.0).max(0.0),
            metrics.cell_width,
            &m.name,
            row_style.clone(),
        );
        if bar_w >= 16.0 && max_weight > 0 && m.weight > 0 {
            let ratio = (m.weight as f32 / max_weight as f32).clamp(0.0, 1.0);
            let fill_w = (bar_w * ratio).max(3.0).min(bar_w);
            scene.push(Prim::Rect {
                rect: Rect::new(bar_x, y + (row_h - pill_h) * 0.5, fill_w, pill_h),
                fill: cx.theme.color(m.provider.token()),
                radius: pill_h * 0.5,
                border: None,
            });
        }
        let in_s = format_opt_compact(m.input);
        let out_s = format_opt_compact(m.output);
        let tasks_s = format_compact(m.tasks);
        draw_right_aligned(
            scene,
            body.x + left_w,
            ty,
            num_col_w,
            metrics,
            &in_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w,
            ty,
            num_col_w,
            metrics,
            &out_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w * 2.0,
            ty,
            num_col_w,
            metrics,
            &tasks_s,
            style(
                metrics.font_size(),
                Weight::Regular,
                cx.theme.color("ui.muted"),
            ),
        );
        y += row_h;
    }
}

fn draw_agents_card(scene: &mut Scene, cx: &DrawCtx<'_>, rect: Rect, hits: &mut Vec<HitRect>) {
    let metrics = cx.metrics;
    let agg = cx.agg;
    let inner = draw_card(scene, rect, cx.theme, metrics, &Card { title: None });
    if inner.w <= 0.0 || inner.h <= 0.0 {
        return;
    }

    let title = "AGENTS";
    let avail = header_right_budget(inner.w, metrics, title);
    let hint = if cx.agent_filter.is_some() {
        pick_fitting(
            &["click again to show all".into(), "click to clear".into()],
            avail,
            metrics,
        )
    } else {
        pick_fitting(
            &[
                "click one to see only its usage".into(),
                "click to filter".into(),
            ],
            avail,
            metrics,
        )
    };
    let body = draw_card_header(scene, inner, cx.theme, metrics, title, &hint);
    if body.w < 40.0 || body.h < 24.0 {
        return;
    }

    let mut y = body.y + 2.0;
    let num_col_w = (metrics.cell_width * 6.8).min(body.w * 0.18);
    let left_w = (body.w - num_col_w * 3.0).max(0.0);
    let (name_w, bar_x, bar_w) = split_name_and_bar(body.x, left_w);

    if y + metrics.cell_height <= body.y + body.h {
        let hdr = style(
            metrics.font_size(),
            Weight::Medium,
            cx.theme.color("widget.table.header"),
        );
        draw_right_aligned(
            scene,
            body.x + left_w,
            y,
            num_col_w,
            metrics,
            "input",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w,
            y,
            num_col_w,
            metrics,
            "output",
            hdr.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w * 2.0,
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
            color: cx.theme.color("widget.table.divider"),
        });
        y += 6.0;
    }

    let row_h = (metrics.cell_height + 10.0).max(22.0);
    let max_tok = agg
        .agents
        .iter()
        .map(|a| a.input.unwrap_or(0).saturating_add(a.output.unwrap_or(0)))
        .max()
        .unwrap_or(0);
    let max_secs = agg.agents.iter().map(|a| a.agent_secs).max().unwrap_or(0);
    let pill_h = 5.0f32.min(row_h * 0.3);
    for a in &agg.agents {
        if y + row_h > body.y + body.h + 1.0 {
            break;
        }
        let row_rect = Rect::new(body.x, y, body.w, row_h - 2.0);
        if a.selected {
            scene.push(Prim::Rect {
                rect: row_rect,
                fill: cx.theme.color("widget.list.selected_bg"),
                radius: 5.0,
                border: Some(Border {
                    width: 1.0,
                    color: cx.theme.color("ui.border.focus"),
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
            fill: cx.theme.color(dot_tok),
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
            cx.theme.color(name_tok),
        );
        let text_x = nx + dot_sz + 8.0;
        draw_text_line(
            scene,
            Point::new(text_x, ty),
            (body.x + name_w - text_x - 4.0).max(0.0),
            metrics.cell_width,
            a.label,
            row_style.clone(),
        );
        if bar_w >= 16.0 {
            let tok = a.input.unwrap_or(0).saturating_add(a.output.unwrap_or(0));
            let fill_w = if max_tok > 0 {
                if tok > 0 {
                    Some((bar_w * (tok as f32 / max_tok as f32)).max(3.0).min(bar_w))
                } else if a.agent_secs > 0 {
                    Some(2.0)
                } else {
                    None
                }
            } else if max_secs > 0 && a.agent_secs > 0 {
                Some(
                    (bar_w * (a.agent_secs as f32 / max_secs as f32))
                        .max(3.0)
                        .min(bar_w),
                )
            } else {
                None
            };
            if let Some(fw) = fill_w {
                scene.push(Prim::Rect {
                    rect: Rect::new(bar_x, row_rect.y + (row_rect.h - pill_h) * 0.5, fw, pill_h),
                    fill: cx.theme.color("chart.input"),
                    radius: pill_h * 0.5,
                    border: None,
                });
            }
        }

        let in_s = format_opt_compact(a.input);
        let out_s = format_opt_compact(a.output);
        let time_s = format_duration(a.agent_secs);
        draw_right_aligned(
            scene,
            body.x + left_w,
            ty,
            num_col_w,
            metrics,
            &in_s,
            row_style.clone(),
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w,
            ty,
            num_col_w,
            metrics,
            &out_s,
            row_style,
        );
        draw_right_aligned(
            scene,
            body.x + left_w + num_col_w * 2.0,
            ty,
            num_col_w,
            metrics,
            &time_s,
            style(
                metrics.font_size(),
                Weight::Regular,
                cx.theme.color("ui.muted"),
            ),
        );

        hits.push(HitRect {
            rect: to_local(cx.root, row_rect),
            target: HitTarget::Agent(a.agent),
        });
        y += row_h;
    }
}

fn split_name_and_bar(origin_x: f32, left_w: f32) -> (f32, f32, f32) {
    if left_w < 120.0 {
        return (left_w, origin_x + left_w, 0.0);
    }
    let name_w = (left_w * 0.58).max(80.0);
    let bar_x = origin_x + name_w + 4.0;
    let bar_w = (left_w - name_w - 10.0).max(0.0);
    (name_w, bar_x, bar_w)
}

fn header_right_budget(inner_w: f32, metrics: TextMetrics, title: &str) -> f32 {
    let title_w = metrics.text_width(title).min(inner_w * 0.55);
    (inner_w - title_w - 8.0).max(0.0)
}

fn pick_fitting(candidates: &[String], max_w: f32, metrics: TextMetrics) -> String {
    for c in candidates {
        if metrics.text_width(c) <= max_w + 1e-3 {
            return c.clone();
        }
    }
    candidates.last().cloned().unwrap_or_default()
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
                (inner.x + inner.w - rw).max(inner.x + title_w + 8.0),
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
