pub mod aggregate;
mod render;
#[cfg(test)]
mod synthetic;

use std::sync::Arc;

use serde_json::Value;
use term_core::{
    Component, Ctx, Event, Handled, Key, Mods, MouseButton, MouseKind, NamedKey, Rect, Scene, Theme,
};
use term_widgets::TextMetrics;

use crate::stats::{Agent, UsageStats};
use aggregate::{Period, aggregate};
use render::{DrawCtx, HitRect, HitTarget, draw_panel};

pub trait UsageSource: Send {
    fn snapshot(&self) -> UsageStats;

    fn is_loading(&self) -> bool {
        false
    }
}

pub struct StaticSource(pub UsageStats);

impl UsageSource for StaticSource {
    fn snapshot(&self) -> UsageStats {
        self.0.clone()
    }
}

pub struct UsagePanel {
    source: Box<dyn UsageSource>,
    stats: UsageStats,
    loading: bool,
    period: Period,
    agent_filter: Option<Agent>,
    metrics: TextMetrics,
    hits: Vec<HitRect>,
    damaged: bool,
}

impl UsagePanel {
    pub fn new(source: Box<dyn UsageSource>, metrics: TextMetrics) -> Self {
        let stats = source.snapshot();
        let loading = source.is_loading();
        Self {
            source,
            stats,
            loading,
            period: Period::Days30,
            agent_filter: None,
            metrics,
            hits: Vec::new(),
            damaged: true,
        }
    }

    pub fn empty(metrics: TextMetrics) -> Self {
        Self::new(Box::new(StaticSource(UsageStats::default())), metrics)
    }

    #[cfg(test)]
    pub fn with_synthetic(metrics: TextMetrics) -> Self {
        Self::new(
            Box::new(StaticSource(synthetic::synthetic_stats())),
            metrics,
        )
    }

    pub fn period(&self) -> Period {
        self.period
    }

    pub fn agent_filter(&self) -> Option<Agent> {
        self.agent_filter
    }

    fn set_period(&mut self, next: Period) {
        if self.period != next {
            self.period = next;
            self.damaged = true;
        }
    }

    fn toggle_agent(&mut self, agent: Agent) {
        self.agent_filter = if self.agent_filter == Some(agent) {
            None
        } else {
            Some(agent)
        };
        self.damaged = true;
    }

    fn refresh_snapshot(&mut self) {
        let next = self.source.snapshot();
        let next_loading = self.source.is_loading();
        let same = Arc::ptr_eq(&next.rows, &self.stats.rows)
            && next.today == self.stats.today
            && next_loading == self.loading;
        if !same && (next != self.stats || next_loading != self.loading) {
            self.stats = next;
            self.loading = next_loading;
            self.damaged = true;
        }
    }

    fn apply_font_change(&mut self, payload: &Value) {
        let cw = payload
            .get("cell_width")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(self.metrics.cell_width);
        let ch = payload
            .get("cell_height")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(self.metrics.cell_height);
        let next = TextMetrics::new(cw, ch);
        if next != self.metrics {
            self.metrics = next;
            self.damaged = true;
        }
    }
}

impl Component for UsagePanel {
    fn on_event(&mut self, ev: &Event, _cx: &mut Ctx) -> Handled {
        match ev {
            Event::Key(k) if k.pressed && k.mods == Mods::NONE => match k.key {
                Key::Char('1') => {
                    self.set_period(Period::Days7);
                    Handled::Yes
                }
                Key::Char('2') => {
                    self.set_period(Period::Days30);
                    Handled::Yes
                }
                Key::Char('3') => {
                    self.set_period(Period::Days90);
                    Handled::Yes
                }
                Key::Char('4') => {
                    self.set_period(Period::All);
                    Handled::Yes
                }
                Key::Named(NamedKey::Left) => {
                    self.set_period(self.period.prev());
                    Handled::Yes
                }
                Key::Named(NamedKey::Right) => {
                    self.set_period(self.period.next());
                    Handled::Yes
                }
                _ => Handled::No,
            },
            Event::Mouse(m) if matches!(m.kind, MouseKind::Down(MouseButton::Left)) => {
                if let Some(hit) = self.hits.iter().copied().find(|h| h.rect.contains(m.pos)) {
                    match hit.target {
                        HitTarget::Period(p) => self.set_period(p),
                        HitTarget::Agent(a) => self.toggle_agent(a),
                    }
                    Handled::Yes
                } else {
                    Handled::No
                }
            }
            Event::Bus(bus) => {
                if bus.name == "app.sync" {
                    self.refresh_snapshot();
                } else if bus.name == "font.changed" {
                    self.apply_font_change(&bus.payload);
                }
                Handled::No
            }
            _ => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        let agg = aggregate(&self.stats, self.period, self.agent_filter);
        self.hits = draw_panel(
            scene,
            &DrawCtx {
                root: area,
                theme,
                metrics: self.metrics,
                agg: &agg,
                period: self.period,
                agent_filter: self.agent_filter,
                loading: self.loading,
            },
        );
        self.damaged = false;
    }

    fn damaged(&self) -> bool {
        self.damaged
    }
}

pub(crate) fn metrics_from_config(config: &Value) -> TextMetrics {
    let cw = config
        .get("cell_width")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(8.0, |v| v as f32);
    let ch = config
        .get("cell_height")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(16.0, |v| v as f32);
    TextMetrics::new(cw, ch)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use term_core::{BusEvent, KeyEvent, MouseEvent, Point, Prim, Registry, ThemeValue, Waker};

    use super::*;
    use crate::UsageModule;
    use crate::stats::Row;
    use term_core::Module;

    fn test_theme() -> Theme {
        let mut reg = Registry::default();
        let mut module = UsageModule::default();
        module.register(&mut reg.for_module(0, "usage"));
        let mut vals = HashMap::new();
        for (idx, tok) in [
            "ui.bg",
            "ui.fg",
            "ui.surface",
            "ui.muted",
            "ui.accent",
            "ui.border.idle",
            "ui.border.focus",
            "ui.tab.active",
            "ui.tab.idle",
            "ui.tab.fg",
            "ui.tab.active_fg",
            "agents.state.working",
            "chart.input",
            "chart.output",
            "chart.up",
            "chart.down",
            "provider.anthropic",
            "provider.openai",
            "provider.google",
        ]
        .iter()
        .enumerate()
        {
            let v = (20 + idx * 10) as u8;
            vals.insert(
                (*tok).into(),
                ThemeValue::Color(term_core::Color::rgb8(
                    v,
                    v.wrapping_add(30),
                    v.wrapping_add(60),
                )),
            );
        }
        Theme::new(vals, &reg.tokens)
    }

    fn cx() -> Ctx {
        Ctx::new(None, true, Waker::new(|| {}))
    }

    fn key(k: Key) -> Event {
        Event::Key(KeyEvent {
            key: k,
            mods: Mods::NONE,
            pressed: true,
            repeat: false,
        })
    }

    fn click(pos: Point) -> Event {
        Event::Mouse(MouseEvent {
            pos,
            kind: MouseKind::Down(MouseButton::Left),
            mods: Mods::NONE,
        })
    }

    fn scene_texts(scene: &Scene) -> Vec<&str> {
        scene
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn keyboard_period_switches_and_idle_produces_zero_damage() {
        let mut panel = UsagePanel::with_synthetic(TextMetrics::new(8.0, 16.0));
        let theme = test_theme();
        let area = Rect::new(40.0, 20.0, 1200.0, 760.0);
        let mut cx = cx();

        assert!(panel.damaged());
        let mut scene = Scene::default();
        panel.draw(area, &mut scene, &theme);
        assert!(!panel.damaged());

        let sync = Event::Bus(BusEvent {
            name: "app.sync".into(),
            payload: Value::Null,
        });
        assert_eq!(panel.on_event(&sync, &mut cx), Handled::No);
        assert!(!panel.damaged());

        assert_eq!(panel.on_event(&key(Key::Char('1')), &mut cx), Handled::Yes);
        assert_eq!(panel.period(), Period::Days7);
        assert!(panel.damaged());

        panel.draw(area, &mut Scene::default(), &theme);
        assert!(!panel.damaged());

        assert_eq!(
            panel.on_event(&key(Key::Named(NamedKey::Right)), &mut cx),
            Handled::Yes
        );
        assert_eq!(panel.period(), Period::Days30);
        assert!(panel.damaged());

        assert_eq!(panel.on_event(&key(Key::Char('4')), &mut cx), Handled::Yes);
        assert_eq!(panel.period(), Period::All);

        assert_eq!(
            panel.on_event(&key(Key::Named(NamedKey::Left)), &mut cx),
            Handled::Yes
        );
        assert_eq!(panel.period(), Period::Days90);

        assert_eq!(
            panel.on_event(&key(Key::Named(NamedKey::Escape)), &mut cx),
            Handled::No
        );
    }

    #[test]
    fn mouse_clicks_switch_period_and_toggle_agent_filter_showing_dash_for_none() {
        let mut panel = UsagePanel::with_synthetic(TextMetrics::new(8.0, 16.0));
        let theme = test_theme();
        let area = Rect::new(100.0, 50.0, 1200.0, 760.0);
        let mut cx = cx();

        let mut scene = Scene::default();
        panel.draw(area, &mut scene, &theme);

        let p90_hit = panel
            .hits
            .iter()
            .find(|h| h.target == HitTarget::Period(Period::Days90))
            .copied()
            .unwrap();
        let p90_center = Point::new(
            p90_hit.rect.x + p90_hit.rect.w * 0.5,
            p90_hit.rect.y + p90_hit.rect.h * 0.5,
        );
        assert_eq!(panel.on_event(&click(p90_center), &mut cx), Handled::Yes);
        assert_eq!(panel.period(), Period::Days90);

        let agy_hit = panel
            .hits
            .iter()
            .find(|h| h.target == HitTarget::Agent(Agent::Agy))
            .copied()
            .unwrap();
        let agy_center = Point::new(
            agy_hit.rect.x + agy_hit.rect.w * 0.5,
            agy_hit.rect.y + agy_hit.rect.h * 0.5,
        );
        assert_eq!(panel.on_event(&click(agy_center), &mut cx), Handled::Yes);
        assert_eq!(panel.agent_filter(), Some(Agent::Agy));

        let mut agy_scene = Scene::default();
        panel.draw(area, &mut agy_scene, &theme);
        let texts = scene_texts(&agy_scene);
        assert!(texts.contains(&"—"));
        assert!(texts.iter().any(|t| t.contains("Antigravity")));

        assert_eq!(panel.on_event(&click(agy_center), &mut cx), Handled::Yes);
        assert_eq!(panel.agent_filter(), None);
    }

    #[test]
    fn dynamic_source_marks_damage_only_when_snapshot_changes() {
        struct SharedSource(Arc<Mutex<UsageStats>>);
        impl UsageSource for SharedSource {
            fn snapshot(&self) -> UsageStats {
                self.0.lock().unwrap().clone()
            }
        }

        let shared = Arc::new(Mutex::new(UsageStats {
            today: 50,
            rows: Arc::from(vec![]),
        }));
        let mut panel = UsagePanel::new(
            Box::new(SharedSource(shared.clone())),
            TextMetrics::new(8.0, 16.0),
        );
        let theme = test_theme();
        let area = Rect::new(0.0, 0.0, 1000.0, 700.0);
        let mut cx = cx();

        panel.draw(area, &mut Scene::default(), &theme);
        assert!(!panel.damaged());

        let sync = Event::Bus(BusEvent {
            name: "app.sync".into(),
            payload: Value::Null,
        });
        panel.on_event(&sync, &mut cx);
        assert!(!panel.damaged());

        *shared.lock().unwrap() = UsageStats {
            today: 50,
            rows: Arc::from(vec![Row {
                day: 50,
                hour: 12,
                weekday: 0,
                agent: Agent::Claude,
                account: None,
                model: "claude-opus-4-6".into(),
                input: Some(1_000),
                cached_input: Some(500),
                output: Some(200),
                turns: 2,
                tasks: 1,
                agent_secs: 600,
            }]),
        };
        panel.on_event(&sync, &mut cx);
        assert!(panel.damaged());
    }

    #[test]
    fn renders_within_area_across_sizes_empty_stats_and_resolves_all_tokens() {
        let mut reg = Registry::default();
        let mut module = UsageModule::default();
        module.register(&mut reg.for_module(0, "usage"));
        let theme = test_theme();
        for decl in &reg.tokens {
            assert_ne!(
                theme.color(decl.name),
                term_core::Color::TRANSPARENT,
                "unresolved token {}",
                decl.name
            );
        }

        let mut panel = UsagePanel::with_synthetic(TextMetrics::new(8.0, 16.0));
        for area in [
            Rect::new(20.0, 10.0, 1280.0, 760.0),
            Rect::new(0.0, 0.0, 520.0, 360.0),
            Rect::new(0.0, 0.0, 120.0, 60.0),
        ] {
            let mut scene = Scene::default();
            panel.draw(area, &mut scene, &theme);
            assert!(matches!(scene.prims.first(), Some(Prim::PushClip(_))));
            assert!(matches!(scene.prims.last(), Some(Prim::PopClip)));
            for prim in &scene.prims {
                match prim {
                    Prim::Rect { rect, .. } => {
                        assert!(rect.x >= area.x - 0.5 && rect.y >= area.y - 0.5);
                        assert!(
                            rect.x + rect.w <= area.x + area.w + 0.5
                                && rect.y + rect.h <= area.y + area.h + 0.5
                        );
                    }
                    Prim::Line { from, to, .. } => {
                        assert!(from.x >= area.x - 0.5 && to.x <= area.x + area.w + 0.5);
                        assert!(from.y >= area.y - 0.5 && to.y <= area.y + area.h + 0.5);
                    }
                    _ => {}
                }
            }
        }

        let mut empty = UsagePanel::empty(TextMetrics::new(8.0, 16.0));
        let mut empty_scene = Scene::default();
        empty.draw(Rect::new(0.0, 0.0, 1000.0, 700.0), &mut empty_scene, &theme);
        let texts = scene_texts(&empty_scene);
        assert!(texts.contains(&"Agent usage"));
        assert!(texts.contains(&"sin datos"));
    }

    #[test]
    fn previous_zero_renders_nuevo_badge() {
        let stats = UsageStats {
            today: 20_780,
            rows: Arc::from(vec![Row {
                day: 20_780,
                hour: 10,
                weekday: 0,
                agent: Agent::Claude,
                account: None,
                model: "claude-opus-4-6".into(),
                input: Some(50_000),
                cached_input: Some(25_000),
                output: Some(5_000),
                turns: 4,
                tasks: 1,
                agent_secs: 600,
            }]),
        };
        let mut panel = UsagePanel::new(Box::new(StaticSource(stats)), TextMetrics::new(8.0, 16.0));
        let theme = test_theme();
        let mut scene = Scene::default();
        panel.draw(Rect::new(0.0, 0.0, 841.0, 677.0), &mut scene, &theme);
        let texts = scene_texts(&scene);
        assert!(texts.contains(&"nuevo"));
    }

    #[test]
    fn no_text_overlap_or_bad_truncation_at_841x677_and_1600x900() {
        let theme = test_theme();
        for (area, metrics) in [
            (
                Rect::new(0.0, 0.0, 841.0, 677.0),
                TextMetrics::new(8.0, 16.0),
            ),
            (
                Rect::new(0.0, 0.0, 841.0, 677.0),
                TextMetrics::new(8.4, 16.8),
            ),
            (
                Rect::new(0.0, 0.0, 1600.0, 900.0),
                TextMetrics::new(8.4, 16.8),
            ),
        ] {
            let mut panel = UsagePanel::with_synthetic(metrics);
            let mut scene = Scene::default();
            panel.draw(area, &mut scene, &theme);

            let texts = scene_texts(&scene);
            assert!(
                texts.contains(&"esc"),
                "esc missing or truncated at {area:?}: {texts:?}"
            );
            assert!(texts.contains(&"18"), "hour 18 missing at {area:?}");
            assert!(texts.contains(&"less"), "less missing at {area:?}");
            assert!(texts.contains(&"more"), "more missing at {area:?}");
            assert!(
                texts.iter().any(|t| t.contains("/day")),
                "tokens/day summary truncated at {area:?}: {texts:?}"
            );

            let boxes: Vec<(Rect, &str)> = scene
                .prims
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { pos, text, style } => {
                        let scale = style.size / metrics.font_size();
                        let w = text.chars().count() as f32 * metrics.cell_width * scale;
                        let h = metrics.cell_height * scale;
                        Some((Rect::new(pos.x, pos.y, w, h), text.as_str()))
                    }
                    _ => None,
                })
                .collect();

            for i in 0..boxes.len() {
                for j in (i + 1)..boxes.len() {
                    let inter = boxes[i].0.intersect(&boxes[j].0);
                    assert!(
                        inter.w <= 0.5 || inter.h <= 0.5,
                        "text overlap at {area:?} ({metrics:?}): {:?} {:?} vs {:?} {:?}",
                        boxes[i].1,
                        boxes[i].0,
                        boxes[j].1,
                        boxes[j].0
                    );
                }
            }
        }
    }

    #[test]
    fn models_and_agents_draw_proportional_bars_without_name_backdrop() {
        let theme = test_theme();
        let area = Rect::new(0.0, 0.0, 1200.0, 760.0);
        let mut panel = UsagePanel::with_synthetic(TextMetrics::new(8.0, 16.0));
        let mut scene = Scene::default();
        panel.draw(area, &mut scene, &theme);

        let mid_x = area.w * 0.5;
        let row3_y = area.h * 0.55;
        let bg_color = theme.color("ui.bg");
        let anthropic = theme.color("provider.anthropic");
        let chart_input = theme.color("chart.input");

        let model_name_backdrops = scene
            .prims
            .iter()
            .filter(|p| {
                matches!(
                    p,
                    Prim::Rect { rect, fill, .. }
                        if *fill == bg_color
                            && rect.y > row3_y
                            && rect.x < mid_x
                            && rect.w < mid_x
                )
            })
            .count();
        assert_eq!(model_name_backdrops, 0);

        let model_bars: Vec<f32> = scene
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { rect, fill, .. }
                    if *fill == anthropic
                        && rect.y > row3_y
                        && rect.x < mid_x
                        && (rect.h - 5.0).abs() < 0.5
                        && rect.w > 6.0 =>
                {
                    Some(rect.w)
                }
                _ => None,
            })
            .collect();
        assert!(
            model_bars.len() >= 2,
            "expected provider bars in MODELS: {model_bars:?}"
        );
        assert!(model_bars[0] > model_bars[1]);

        let agent_bars: Vec<f32> = scene
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { rect, fill, .. }
                    if *fill == chart_input
                        && rect.y > row3_y
                        && rect.x > mid_x
                        && (rect.h - 5.0).abs() < 0.5 =>
                {
                    Some(rect.w)
                }
                _ => None,
            })
            .collect();
        assert!(
            agent_bars.len() >= 2,
            "expected grey bars in AGENTS: {agent_bars:?}"
        );
        assert!(agent_bars[0] > agent_bars[1]);
    }
}
