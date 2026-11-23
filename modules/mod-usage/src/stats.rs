use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
    Agy,
}

/// One bucket: a local hour, one agent and one model. Missing source data is `None`, never 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Local days since 1970-01-01.
    pub day: i32,
    /// Local hour, 0..24.
    pub hour: u8,
    /// Local weekday, 0 = Monday.
    pub weekday: u8,
    pub agent: Agent,
    /// Account name from `[modules.usage] accounts`; `None` for codex and agy.
    pub account: Option<String>,
    pub model: String,
    pub input: Option<u64>,
    pub cached_input: Option<u64>,
    pub output: Option<u64>,
    pub turns: u32,
    /// Sessions that started in this bucket.
    pub tasks: u32,
    /// Session time in this bucket; gaps over 5 min between events do not count.
    pub agent_secs: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageStats {
    pub rows: Arc<[Row]>,
    /// Local days since 1970-01-01 when the snapshot was taken.
    pub today: i32,
}
