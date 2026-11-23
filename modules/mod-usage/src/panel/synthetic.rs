use std::sync::Arc;

use crate::stats::{Agent, Row, UsageStats};

const SYNTHETIC_TODAY: i32 = 20_780;
const SYNTHETIC_DAYS: i32 = 100;

pub fn synthetic_stats() -> UsageStats {
    let mut rows = Vec::new();
    let claude_models = [
        (
            "claude-opus-4-6",
            92_000_000u64,
            1_100_000u64,
            18u32,
            3u32,
            4_200u32,
        ),
        ("claude-sonnet-4-6", 54_000_000, 820_000, 15, 2, 3_100),
        ("claude-haiku-4-5", 14_000_000, 290_000, 9, 2, 1_200),
        ("claude-sonnet-4-5", 7_500_000, 160_000, 5, 1, 780),
        ("claude-opus-4-5", 4_200_000, 95_000, 3, 1, 540),
    ];
    let codex_models = [
        ("gpt-5.4", 26_000_000u64, 620_000u64, 11u32, 2u32, 2_400u32),
        ("gpt-5.3-codex", 11_000_000, 280_000, 6, 1, 1_150),
        ("o4-mini", 3_400_000, 95_000, 4, 1, 480),
    ];
    let agy_models = [
        ("gemini-2.5-pro", 14u32, 2u32, 2_800u32),
        ("gemini-2.5-flash", 8, 1, 1_100),
    ];

    let start = SYNTHETIC_TODAY - (SYNTHETIC_DAYS - 1);
    for offset in 0..SYNTHETIC_DAYS {
        let day = start + offset;
        let weekday = ((day + 3).rem_euclid(7)) as u8;
        let weekend = weekday >= 5;
        let wave = 75 + ((offset * 17 + i32::from(weekday) * 11) % 55) as u64;
        let growth = 85 + (offset as u64 * 35) / SYNTHETIC_DAYS as u64;
        let scale = if weekend {
            (wave * growth) / 220
        } else {
            (wave * growth) / 100
        };

        if weekend && offset % 3 == 0 {
            continue;
        }

        for (i, &(model, base_in, base_out, base_turns, base_tasks, base_secs)) in
            claude_models.iter().enumerate()
        {
            if i >= 3 && (offset + i as i32) % 3 != 0 {
                continue;
            }
            let hour = (9 + ((offset * 3 + i as i32 * 5) % 12)) as u8;
            let total_input = (base_in * scale) / 100;
            let cached = (total_input * 88) / 100;
            let uncached = total_input.saturating_sub(cached);
            let output = (base_out * scale) / 100;
            rows.push(Row {
                day,
                hour,
                weekday,
                agent: Agent::Claude,
                account: Some("main".into()),
                model: model.into(),
                input: Some(uncached),
                cached_input: Some(cached),
                output: Some(output),
                turns: ((u64::from(base_turns) * scale) / 100).max(1) as u32,
                tasks: ((u64::from(base_tasks) * scale) / 100).max(1) as u32,
                agent_secs: ((u64::from(base_secs) * scale) / 100).max(120) as u32,
            });
        }

        for (i, &(model, base_in, base_out, base_turns, base_tasks, base_secs)) in
            codex_models.iter().enumerate()
        {
            if i >= 1 && (offset + i as i32) % 2 != 0 {
                continue;
            }
            let hour = (11 + ((offset * 5 + i as i32 * 4) % 10)) as u8;
            let total_input = (base_in * scale) / 100;
            let cached = (total_input * 79) / 100;
            let uncached = total_input.saturating_sub(cached);
            let output = (base_out * scale) / 100;
            rows.push(Row {
                day,
                hour,
                weekday,
                agent: Agent::Codex,
                account: None,
                model: model.into(),
                input: Some(uncached),
                cached_input: Some(cached),
                output: Some(output),
                turns: ((u64::from(base_turns) * scale) / 100).max(1) as u32,
                tasks: ((u64::from(base_tasks) * scale) / 100).max(1) as u32,
                agent_secs: ((u64::from(base_secs) * scale) / 100).max(120) as u32,
            });
        }

        for (i, &(model, base_turns, base_tasks, base_secs)) in agy_models.iter().enumerate() {
            if i == 1 && offset % 2 != 0 {
                continue;
            }
            let hour = (10 + ((offset * 7 + i as i32 * 3) % 11)) as u8;
            rows.push(Row {
                day,
                hour,
                weekday,
                agent: Agent::Agy,
                account: None,
                model: model.into(),
                input: None,
                cached_input: None,
                output: None,
                turns: ((u64::from(base_turns) * scale) / 100).max(1) as u32,
                tasks: ((u64::from(base_tasks) * scale) / 100).max(1) as u32,
                agent_secs: ((u64::from(base_secs) * scale) / 100).max(120) as u32,
            });
        }
    }

    UsageStats {
        rows: Arc::from(rows),
        today: SYNTHETIC_TODAY,
    }
}
