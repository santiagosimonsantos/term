use std::collections::{BTreeMap, HashMap};

use crate::stats::{Agent, UsageStats};

pub const MAX_VISIBLE_MODELS: usize = 6;

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Days7,
    Days30,
    Days90,
    All,
}

impl Period {
    pub const ALL: [Self; 4] = [Self::Days7, Self::Days30, Self::Days90, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7 days",
            Self::Days30 => "30 days",
            Self::Days90 => "90 days",
            Self::All => "All",
        }
    }

    pub fn days(self) -> Option<i32> {
        match self {
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Days90 => Some(90),
            Self::All => None,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Days7 => Self::Days7,
            Self::Days30 => Self::Days7,
            Self::Days90 => Self::Days30,
            Self::All => Self::Days90,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Days7 => Self::Days30,
            Self::Days30 => Self::Days90,
            Self::Days90 => Self::All,
            Self::All => Self::All,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Provider {
    Anthropic,
    Google,
    OpenAi,
    Other,
}

impl Provider {
    pub fn from_model(model: &str) -> Self {
        let m = model.to_ascii_lowercase();
        if m.contains("claude") || m.contains("sonnet") || m.contains("opus") || m.contains("haiku")
        {
            Self::Anthropic
        } else if m.contains("gemini") || m.contains("gemma") {
            Self::Google
        } else if m.contains("gpt")
            || m.contains("codex")
            || m.starts_with("o1")
            || m.starts_with("o3")
            || m.starts_with("o4")
        {
            Self::OpenAi
        } else {
            Self::Other
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::Google => "Google",
            Self::OpenAi => "OpenAI",
            Self::Other => "Other",
        }
    }

    pub fn token(self) -> &'static str {
        match self {
            Self::Anthropic => "provider.anthropic",
            Self::Google => "provider.google",
            Self::OpenAi => "provider.openai",
            Self::Other => "ui.muted",
        }
    }
}

pub fn agent_label(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "Claude Code",
        Agent::Agy => "Antigravity",
        Agent::Codex => "Codex",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderShare {
    pub provider: Provider,
    pub weight: f32,
    pub pct: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRow {
    pub name: String,
    pub provider: Provider,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub tasks: u64,
    pub weight: u64,
    pub is_more: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub agent: Agent,
    pub label: &'static str,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub agent_secs: u64,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delta {
    Pct(i32),
    New,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageAggregate {
    pub is_empty: bool,
    pub start_day: i32,
    pub end_day: i32,
    pub total_days: usize,
    pub active_days: usize,
    pub input: Option<u64>,
    pub cached_input: Option<u64>,
    pub output: Option<u64>,
    pub tasks: u64,
    pub turns: u64,
    pub agent_secs: u64,
    pub input_delta: Option<Delta>,
    pub output_delta: Option<Delta>,
    pub tasks_delta: Option<Delta>,
    pub agent_secs_delta: Option<Delta>,
    pub cache_pct: Option<u32>,
    pub avg_tokens_per_day: Option<u64>,
    pub daily_input: Vec<f32>,
    pub daily_output: Vec<f32>,
    pub daily_tasks: Vec<f32>,
    pub daily_secs: Vec<f32>,
    pub max_daily_input: u64,
    pub max_daily_output: u64,
    pub heatmap: [f32; 168],
    pub peak_slot: Option<(u8, u8)>,
    pub total_models: usize,
    pub providers: Vec<ProviderShare>,
    pub models: Vec<ModelRow>,
    pub agents: Vec<AgentRow>,
}

pub fn aggregate(
    stats: &UsageStats,
    period: Period,
    agent_filter: Option<Agent>,
) -> UsageAggregate {
    let end_day = stats.today;
    let (start_day, prev_range) = match period.days() {
        Some(n) => {
            let start = end_day - (n - 1);
            (start, Some((start - n, start - 1)))
        }
        None => {
            let earliest = stats
                .rows
                .iter()
                .map(|r| r.day)
                .min()
                .map_or(end_day, |d| d.min(end_day));
            (earliest, None)
        }
    };
    let total_days = (end_day - start_day + 1).max(1) as usize;

    let mut input: Option<u64> = None;
    let mut cached_input: Option<u64> = None;
    let mut output: Option<u64> = None;
    let mut tasks: u64 = 0;
    let mut turns: u64 = 0;
    let mut agent_secs: u64 = 0;

    let mut prev_input: Option<u64> = None;
    let mut prev_output: Option<u64> = None;
    let mut prev_tasks: u64 = 0;
    let mut prev_secs: u64 = 0;

    let mut day_in = vec![0u64; total_days];
    let mut day_out = vec![0u64; total_days];
    let mut day_tasks = vec![0u64; total_days];
    let mut day_secs = vec![0u64; total_days];
    let mut day_active = vec![false; total_days];
    let mut heat_raw = [0u64; 168];

    struct ModelAcc {
        provider: Provider,
        input: Option<u64>,
        output: Option<u64>,
        tasks: u64,
        agent_secs: u64,
    }
    let mut model_map: HashMap<String, ModelAcc> = HashMap::new();

    struct AgentAcc {
        input: Option<u64>,
        output: Option<u64>,
        agent_secs: u64,
    }
    let mut agent_map: BTreeMap<Agent, AgentAcc> = BTreeMap::new();

    for row in stats.rows.iter() {
        agent_map.entry(row.agent).or_insert(AgentAcc {
            input: None,
            output: None,
            agent_secs: 0,
        });

        let row_input = sum_opt(row.input, row.cached_input);
        let in_curr = row.day >= start_day && row.day <= end_day;
        if in_curr && let Some(acc) = agent_map.get_mut(&row.agent) {
            add_opt(&mut acc.input, row_input);
            add_opt(&mut acc.output, row.output);
            acc.agent_secs = acc.agent_secs.saturating_add(u64::from(row.agent_secs));
        }

        if let Some(filter) = agent_filter
            && row.agent != filter
        {
            continue;
        }

        if in_curr {
            add_opt(&mut input, row_input);
            add_opt(&mut cached_input, row.cached_input);
            add_opt(&mut output, row.output);
            tasks = tasks.saturating_add(u64::from(row.tasks));
            turns = turns.saturating_add(u64::from(row.turns));
            agent_secs = agent_secs.saturating_add(u64::from(row.agent_secs));

            let idx = (row.day - start_day) as usize;
            if idx < total_days {
                day_in[idx] = day_in[idx].saturating_add(row_input.unwrap_or(0));
                day_out[idx] = day_out[idx].saturating_add(row.output.unwrap_or(0));
                day_tasks[idx] = day_tasks[idx].saturating_add(u64::from(row.tasks));
                day_secs[idx] = day_secs[idx].saturating_add(u64::from(row.agent_secs));
                if row.turns > 0
                    || row.tasks > 0
                    || row.agent_secs > 0
                    || row_input.unwrap_or(0) > 0
                    || row.output.unwrap_or(0) > 0
                {
                    day_active[idx] = true;
                }
            }

            let wd = usize::from(row.weekday % 7);
            let hr = usize::from(row.hour % 24);
            let activity = if row.agent_secs > 0 {
                u64::from(row.agent_secs)
            } else {
                u64::from(row.turns.max(row.tasks))
            };
            heat_raw[wd * 24 + hr] = heat_raw[wd * 24 + hr].saturating_add(activity);

            if !row.model.is_empty() {
                let entry = model_map
                    .entry(row.model.clone())
                    .or_insert_with(|| ModelAcc {
                        provider: Provider::from_model(&row.model),
                        input: None,
                        output: None,
                        tasks: 0,
                        agent_secs: 0,
                    });
                add_opt(&mut entry.input, row_input);
                add_opt(&mut entry.output, row.output);
                entry.tasks = entry.tasks.saturating_add(u64::from(row.tasks));
                entry.agent_secs = entry.agent_secs.saturating_add(u64::from(row.agent_secs));
            }
        } else if let Some((ps, pe)) = prev_range
            && row.day >= ps
            && row.day <= pe
        {
            add_opt(&mut prev_input, row_input);
            add_opt(&mut prev_output, row.output);
            prev_tasks = prev_tasks.saturating_add(u64::from(row.tasks));
            prev_secs = prev_secs.saturating_add(u64::from(row.agent_secs));
        }
    }

    let active_days = day_active.iter().filter(|&&a| a).count();
    let avg_tokens_per_day = if (input.is_some() || output.is_some()) && active_days > 0 {
        Some(input.unwrap_or(0).saturating_add(output.unwrap_or(0)) / active_days as u64)
    } else {
        None
    };

    let cache_pct = match (cached_input, input) {
        (Some(c), Some(i)) if i > 0 => {
            Some(((c as f64 / i as f64) * 100.0).round().min(100.0) as u32)
        }
        _ => None,
    };

    let has_prev_window = prev_range.is_some();
    let input_delta = calc_delta(has_prev_window, input, prev_input);
    let output_delta = calc_delta(has_prev_window, output, prev_output);
    let tasks_delta = calc_delta(has_prev_window, Some(tasks), Some(prev_tasks));
    let agent_secs_delta = calc_delta(has_prev_window, Some(agent_secs), Some(prev_secs));

    let max_daily_input = day_in.iter().copied().max().unwrap_or(0);
    let max_daily_output = day_out.iter().copied().max().unwrap_or(0);

    let max_heat = heat_raw.iter().copied().max().unwrap_or(0);
    let mut heatmap = [0.0f32; 168];
    let mut peak_slot = None;
    if max_heat > 0 {
        for (idx, &v) in heat_raw.iter().enumerate() {
            heatmap[idx] = v as f32 / max_heat as f32;
            if v == max_heat && peak_slot.is_none() {
                peak_slot = Some(((idx / 24) as u8, (idx % 24) as u8));
            }
        }
    }

    let mut all_models: Vec<ModelRow> = model_map
        .into_iter()
        .map(|(name, acc)| {
            let tokens = acc
                .input
                .unwrap_or(0)
                .saturating_add(acc.output.unwrap_or(0));
            let weight = if tokens > 0 {
                tokens
            } else {
                acc.tasks.max(acc.agent_secs)
            };
            ModelRow {
                name,
                provider: acc.provider,
                input: acc.input,
                output: acc.output,
                tasks: acc.tasks,
                weight,
                is_more: false,
            }
        })
        .collect();
    all_models.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| b.tasks.cmp(&a.tasks))
            .then_with(|| a.name.cmp(&b.name))
    });

    let total_models = all_models.len();
    let mut provider_totals: BTreeMap<Provider, u64> = BTreeMap::new();
    for m in &all_models {
        let w = m.weight.max(1);
        *provider_totals.entry(m.provider).or_insert(0) += w;
    }
    let total_provider_w: u64 = provider_totals.values().copied().sum();
    let mut providers: Vec<ProviderShare> = provider_totals
        .into_iter()
        .map(|(provider, w)| {
            let pct = if total_provider_w > 0 {
                ((w as f64 / total_provider_w as f64) * 100.0).round() as u32
            } else {
                0
            };
            ProviderShare {
                provider,
                weight: w as f32,
                pct,
            }
        })
        .collect();
    providers.sort_by(|a, b| {
        b.weight
            .total_cmp(&a.weight)
            .then_with(|| a.provider.cmp(&b.provider))
    });

    let models = if all_models.len() > MAX_VISIBLE_MODELS {
        let mut visible = all_models[..MAX_VISIBLE_MODELS].to_vec();
        let rest = &all_models[MAX_VISIBLE_MODELS..];
        let mut more_in: Option<u64> = None;
        let mut more_out: Option<u64> = None;
        let mut more_tasks: u64 = 0;
        let mut more_weight: u64 = 0;
        for m in rest {
            add_opt(&mut more_in, m.input);
            add_opt(&mut more_out, m.output);
            more_tasks = more_tasks.saturating_add(m.tasks);
            more_weight = more_weight.saturating_add(m.weight);
        }
        visible.push(ModelRow {
            name: format!("{} more", rest.len()),
            provider: Provider::Other,
            input: more_in,
            output: more_out,
            tasks: more_tasks,
            weight: more_weight,
            is_more: true,
        });
        visible
    } else {
        all_models
    };

    let mut agents: Vec<AgentRow> = agent_map
        .into_iter()
        .map(|(agent, acc)| AgentRow {
            agent,
            label: agent_label(agent),
            input: acc.input,
            output: acc.output,
            agent_secs: acc.agent_secs,
            selected: agent_filter == Some(agent),
        })
        .collect();
    agents.sort_by(|a, b| {
        let ta = a.input.unwrap_or(0).saturating_add(a.output.unwrap_or(0));
        let tb = b.input.unwrap_or(0).saturating_add(b.output.unwrap_or(0));
        tb.cmp(&ta)
            .then_with(|| b.agent_secs.cmp(&a.agent_secs))
            .then_with(|| a.agent.cmp(&b.agent))
    });

    UsageAggregate {
        is_empty: stats.rows.is_empty(),
        start_day,
        end_day,
        total_days,
        active_days,
        input,
        cached_input,
        output,
        tasks,
        turns,
        agent_secs,
        input_delta,
        output_delta,
        tasks_delta,
        agent_secs_delta,
        cache_pct,
        avg_tokens_per_day,
        daily_input: day_in.into_iter().map(|v| v as f32).collect(),
        daily_output: day_out.into_iter().map(|v| v as f32).collect(),
        daily_tasks: day_tasks.into_iter().map(|v| v as f32).collect(),
        daily_secs: day_secs.into_iter().map(|v| v as f32).collect(),
        max_daily_input,
        max_daily_output,
        heatmap,
        peak_slot,
        total_models,
        providers,
        models,
        agents,
    }
}

fn add_opt(acc: &mut Option<u64>, val: Option<u64>) {
    if let Some(v) = val {
        *acc = Some(acc.unwrap_or(0).saturating_add(v));
    }
}

fn sum_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.saturating_add(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn calc_delta(has_prev_window: bool, curr: Option<u64>, prev: Option<u64>) -> Option<Delta> {
    if !has_prev_window {
        return None;
    }
    match (curr, prev) {
        (Some(c), Some(p)) if p > 0 => {
            let pct = (((c as f64 - p as f64) / p as f64) * 100.0)
                .round()
                .clamp(-99.0, 999.0) as i32;
            Some(Delta::Pct(pct))
        }
        (Some(c), _) if c > 0 => Some(Delta::New),
        _ => None,
    }
}

pub fn format_compact(v: u64) -> String {
    if v >= 1_000_000_000 {
        let g = v as f64 / 1_000_000_000.0;
        if g < 10.0 {
            format!("{g:.2}B")
        } else {
            format!("{g:.1}B")
        }
    } else if v >= 1_000_000 {
        let m = v as f64 / 1_000_000.0;
        if m < 10.0 {
            format!("{m:.1}M")
        } else {
            format!("{m:.0}M")
        }
    } else if v >= 1_000 {
        let k = v as f64 / 1_000.0;
        if k < 10.0 {
            format!("{k:.1}K")
        } else {
            format!("{k:.0}K")
        }
    } else {
        v.to_string()
    }
}

pub fn format_opt_compact(v: Option<u64>) -> String {
    v.map_or_else(|| "—".into(), format_compact)
}

pub fn format_duration(secs: u64) -> String {
    if secs >= 36_000 {
        format!("{}h", secs / 3_600)
    } else if secs >= 3_600 {
        let h = secs / 3_600;
        let m = (secs % 3_600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        format!("{}m", secs / 60)
    }
}

pub fn format_delta(delta: Delta) -> String {
    match delta {
        Delta::New => "nuevo".into(),
        Delta::Pct(d) if d > 0 => format!("+{d}%"),
        Delta::Pct(d) => format!("{d}%"),
    }
}

pub fn format_peak(peak: Option<(u8, u8)>) -> String {
    match peak {
        Some((wd, hr)) => {
            let day = WEEKDAYS.get(usize::from(wd)).copied().unwrap_or("Mon");
            format!("most active {day} {hr} h")
        }
        None => "—".into(),
    }
}

pub fn format_short_date(days: i32) -> String {
    let (_, m, d) = civil_from_days(days);
    let mon = MONTHS.get((m - 1) as usize).copied().unwrap_or("Jan");
    format!("{mon} {d}")
}

pub fn format_date_range(start: i32, end: i32) -> String {
    let (sy, sm, sd) = civil_from_days(start);
    let (ey, _, _) = civil_from_days(end);
    let mon = MONTHS.get((sm - 1) as usize).copied().unwrap_or("Jan");
    if sy == ey {
        format!("{mon} {sd} – today")
    } else {
        format!("{mon} {sd}, {sy} – today")
    }
}

pub fn civil_from_days(days: i32) -> (i32, u32, u32) {
    let z = i64::from(days) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::stats::Row;

    fn row(day: i32, agent: Agent, model: &str, input: Option<u64>, output: Option<u64>) -> Row {
        Row {
            day,
            hour: 10,
            weekday: 2,
            agent,
            account: None,
            model: model.into(),
            input,
            cached_input: input,
            output,
            turns: 10,
            tasks: 2,
            agent_secs: 1800,
        }
    }

    #[test]
    fn preserves_none_and_computes_deltas_against_previous_period() {
        let stats = UsageStats {
            today: 100,
            rows: Arc::from(vec![
                row(90, Agent::Claude, "claude-opus-4-6", Some(100), Some(20)),
                row(99, Agent::Claude, "claude-opus-4-6", Some(150), Some(30)),
                row(99, Agent::Agy, "", None, None),
            ]),
        };

        let all_7 = aggregate(&stats, Period::Days7, None);
        assert_eq!(all_7.input, Some(300));
        assert_eq!(all_7.output, Some(30));
        assert_eq!(all_7.input_delta, Some(Delta::Pct(50)));
        assert_eq!(all_7.output_delta, Some(Delta::Pct(50)));
        assert_eq!(all_7.cache_pct, Some(50));
        assert_eq!(all_7.tasks, 4);
        assert_eq!(all_7.models.len(), 1);
        assert_eq!(all_7.agents.len(), 2);

        let agy_only = aggregate(&stats, Period::Days7, Some(Agent::Agy));
        assert_eq!(agy_only.input, None);
        assert_eq!(agy_only.output, None);
        assert_eq!(agy_only.cache_pct, None);
        assert_eq!(agy_only.input_delta, None);
        assert_eq!(agy_only.tasks, 2);
        assert_eq!(agy_only.tasks_delta, Some(Delta::New));
        assert_eq!(agy_only.agent_secs_delta, Some(Delta::New));
        assert_eq!(agy_only.agents.len(), 2);
        assert!(
            agy_only
                .agents
                .iter()
                .any(|a| a.agent == Agent::Agy && a.selected)
        );
    }

    #[test]
    fn zero_previous_period_with_current_activity_reports_new_delta() {
        let stats = UsageStats {
            today: 100,
            rows: Arc::from(vec![row(
                100,
                Agent::Claude,
                "claude-opus-4-6",
                Some(500),
                Some(50),
            )]),
        };
        let d7 = aggregate(&stats, Period::Days7, None);
        assert_eq!(d7.input_delta, Some(Delta::New));
        assert_eq!(d7.output_delta, Some(Delta::New));
        assert_eq!(d7.tasks_delta, Some(Delta::New));
        assert_eq!(d7.agent_secs_delta, Some(Delta::New));
        assert_eq!(format_delta(Delta::New), "nuevo");

        let all = aggregate(&stats, Period::All, None);
        assert_eq!(all.input_delta, None);
        assert_eq!(all.tasks_delta, None);
    }

    #[test]
    fn clamps_extreme_deltas_to_999_and_minus_99() {
        let spike = UsageStats {
            today: 100,
            rows: Arc::from(vec![
                row(90, Agent::Claude, "claude-opus-4-6", Some(1), Some(1)),
                row(
                    100,
                    Agent::Claude,
                    "claude-opus-4-6",
                    Some(100_000),
                    Some(10_000),
                ),
            ]),
        };
        let agg = aggregate(&spike, Period::Days7, None);
        assert_eq!(agg.input_delta, Some(Delta::Pct(999)));
        assert_eq!(format_delta(agg.input_delta.unwrap()), "+999%");

        let drop = UsageStats {
            today: 100,
            rows: Arc::from(vec![
                row(90, Agent::Claude, "claude-opus-4-6", Some(1_000), Some(100)),
                row(100, Agent::Claude, "claude-opus-4-6", Some(0), Some(0)),
            ]),
        };
        let agg = aggregate(&drop, Period::Days7, None);
        assert_eq!(agg.input_delta, Some(Delta::Pct(-99)));
        assert_eq!(format_delta(agg.input_delta.unwrap()), "-99%");
    }

    #[test]
    fn rolls_up_models_beyond_six() {
        let rows: Vec<Row> = (0..9)
            .map(|i| {
                row(
                    100,
                    Agent::Claude,
                    &format!("claude-model-{i}"),
                    Some((i as u64 + 1) * 1000),
                    Some(100),
                )
            })
            .collect();
        let agg = aggregate(
            &UsageStats {
                today: 100,
                rows: Arc::from(rows),
            },
            Period::Days7,
            None,
        );
        assert_eq!(agg.total_models, 9);
        assert_eq!(agg.models.len(), 7);
        assert!(agg.models[6].is_more);
        assert_eq!(agg.models[6].name, "3 more");
        assert_eq!(agg.models[6].input, Some(12_000));
    }

    #[test]
    fn civil_date_and_formatters_work() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_780), (2026, 11, 23));
        assert_eq!(format_compact(4_810_000_000), "4.81B");
        assert_eq!(format_compact(72_000_000), "72M");
        assert_eq!(format_compact(1_420), "1.4K");
        assert_eq!(format_opt_compact(None), "—");
        assert_eq!(format_duration(134 * 3600), "134h");
        assert_eq!(format_duration(90 * 60), "1h 30m");
        assert_eq!(format_duration(45 * 60), "45m");
    }
}
