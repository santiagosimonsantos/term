mod cache;
mod tz;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use serde_json::Value;
use term_core::Waker;

use crate::stats::{Agent, Row, UsageStats};
use tz::{Tz, now_unix_secs, parse_timestamp_secs, system_time_unix_secs};

const MAX_GAP_SECS: i64 = 300;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub claude: Vec<(String, PathBuf)>,
    pub codex: Option<PathBuf>,
    pub agy: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Claude { account: String },
    Codex,
    AgyTranscript,
    AgyFallback,
}

impl SourceKind {
    fn agent(&self) -> Agent {
        match self {
            Self::Claude { .. } => Agent::Claude,
            Self::Codex => Agent::Codex,
            Self::AgyTranscript | Self::AgyFallback => Agent::Agy,
        }
    }

    fn account(&self) -> Option<&str> {
        match self {
            Self::Claude { account } => Some(account.as_str()),
            Self::Codex | Self::AgyTranscript | Self::AgyFallback => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BucketKey {
    pub(crate) day: i32,
    pub(crate) hour: u8,
    pub(crate) weekday: u8,
    pub(crate) model: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BucketAcc {
    pub(crate) input: Option<u64>,
    pub(crate) cached_input: Option<u64>,
    pub(crate) output: Option<u64>,
    pub(crate) turns: u32,
    pub(crate) tasks: u32,
    pub(crate) agent_secs: u32,
}

impl BucketAcc {
    fn add_tokens(&mut self, input: u64, cached_input: u64, output: u64) {
        self.input = Some(self.input.unwrap_or(0).saturating_add(input));
        self.cached_input = Some(self.cached_input.unwrap_or(0).saturating_add(cached_input));
        self.output = Some(self.output.unwrap_or(0).saturating_add(output));
    }

    fn merge(&mut self, other: &Self) {
        self.input = merge_opt(self.input, other.input);
        self.cached_input = merge_opt(self.cached_input, other.cached_input);
        self.output = merge_opt(self.output, other.output);
        self.turns = self.turns.saturating_add(other.turns);
        self.tasks = self.tasks.saturating_add(other.tasks);
        self.agent_secs = self.agent_secs.saturating_add(other.agent_secs);
    }
}

fn merge_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.saturating_add(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClaudeMsg {
    pub(crate) day: i32,
    pub(crate) hour: u8,
    pub(crate) weekday: u8,
    pub(crate) model: String,
    pub(crate) input: u64,
    pub(crate) cached_input: u64,
    pub(crate) output: u64,
}

impl ClaudeMsg {
    fn weight(&self) -> (u64, u64, u64, u64) {
        let total = self
            .input
            .saturating_add(self.cached_input)
            .saturating_add(self.output);
        (total, self.output, self.input, self.cached_input)
    }
}

fn keep_larger_msg(slot: &mut ClaudeMsg, candidate: ClaudeMsg) {
    if candidate.weight() > slot.weight() {
        *slot = candidate;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CodexTotals {
    pub(crate) input: u64,
    pub(crate) cached: u64,
    pub(crate) cache_write: u64,
    pub(crate) output: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileState {
    pub(crate) kind: SourceKind,
    pub(crate) offset: u64,
    pub(crate) mtime: i64,
    pub(crate) model: Option<String>,
    pub(crate) first_ts: Option<i64>,
    pub(crate) last_ts: Option<i64>,
    pub(crate) task_bucket: Option<(i32, u8, u8)>,
    pub(crate) task_committed: bool,
    pub(crate) claude_msgs: BTreeMap<String, ClaudeMsg>,
    pub(crate) codex_totals: Option<CodexTotals>,
    pub(crate) pending_secs: Vec<(i32, u8, u8, u32)>,
    pub(crate) buckets: BTreeMap<BucketKey, BucketAcc>,
}

impl FileState {
    fn new(kind: SourceKind) -> Self {
        Self {
            kind,
            offset: 0,
            mtime: 0,
            model: None,
            first_ts: None,
            last_ts: None,
            task_bucket: None,
            task_committed: false,
            claude_msgs: BTreeMap::new(),
            codex_totals: None,
            pending_secs: Vec::new(),
            buckets: BTreeMap::new(),
        }
    }

    fn bucket_mut(&mut self, day: i32, hour: u8, weekday: u8, model: &str) -> &mut BucketAcc {
        self.buckets
            .entry(BucketKey {
                day,
                hour,
                weekday,
                model: model.to_owned(),
            })
            .or_default()
    }

    fn set_model(&mut self, model: String) {
        if model.is_empty() {
            return;
        }
        if self.model.is_none() {
            self.model = Some(model.clone());
            self.flush_pending(&model);
        } else {
            self.model = Some(model);
        }
    }

    fn flush_pending(&mut self, model: &str) {
        if !self.task_committed
            && let Some((day, hour, weekday)) = self.task_bucket
        {
            self.bucket_mut(day, hour, weekday, model).tasks += 1;
            self.task_committed = true;
        }
        let pending = std::mem::take(&mut self.pending_secs);
        for (day, hour, weekday, secs) in pending {
            let acc = self.bucket_mut(day, hour, weekday, model);
            acc.agent_secs = acc.agent_secs.saturating_add(secs);
        }
    }

    fn record_timestamp(&mut self, ts: i64, tz: &Tz) {
        if self.first_ts.is_none() {
            self.first_ts = Some(ts);
            let bucket = tz.local_bucket(ts);
            self.task_bucket = Some(bucket);
            if let Some(model) = self.model.clone() {
                self.bucket_mut(bucket.0, bucket.1, bucket.2, &model).tasks += 1;
                self.task_committed = true;
            }
        }
        if let Some(prev) = self.last_ts {
            if ts > prev {
                let dt = ts - prev;
                if dt <= MAX_GAP_SECS {
                    self.add_span(prev, ts, tz);
                }
                self.last_ts = Some(ts);
            }
        } else {
            self.last_ts = Some(ts);
        }
    }

    fn add_span(&mut self, start: i64, end: i64, tz: &Tz) {
        let mut cursor = start;
        while cursor < end {
            let offset = i64::from(tz.offset_secs(cursor));
            let local = cursor.saturating_add(offset);
            let next_hour_local = (local.div_euclid(3600) + 1) * 3600;
            let next_hour_utc = next_hour_local.saturating_sub(offset);
            let seg_end = end.min(next_hour_utc.max(cursor + 1));
            let secs = (seg_end - cursor) as u32;
            let (day, hour, weekday) = tz.local_bucket(cursor);
            if let Some(model) = self.model.clone() {
                let acc = self.bucket_mut(day, hour, weekday, &model);
                acc.agent_secs = acc.agent_secs.saturating_add(secs);
            } else {
                self.pending_secs.push((day, hour, weekday, secs));
            }
            cursor = seg_end;
        }
    }
}

pub struct Index {
    files: BTreeMap<PathBuf, FileState>,
    claude_dedup: BTreeMap<(String, String), ClaudeMsg>,
    tz: Tz,
    dirty: bool,
    bytes_read: u64,
}

impl Default for Index {
    fn default() -> Self {
        Self::new()
    }
}

impl Index {
    pub fn new() -> Self {
        Self::with_tz(Tz::system())
    }

    pub fn load(cache_path: &Path) -> Self {
        let tz = Tz::system();
        let files = cache::load_files(cache_path, tz.signature()).unwrap_or_default();
        let mut idx = Self {
            files,
            claude_dedup: BTreeMap::new(),
            tz,
            dirty: false,
            bytes_read: 0,
        };
        idx.rebuild_claude_dedup();
        idx
    }

    pub fn save(&mut self, cache_path: &Path) -> io::Result<()> {
        cache::save_files(cache_path, self.tz.signature(), &self.files)?;
        self.dirty = false;
        Ok(())
    }

    fn with_tz(tz: Tz) -> Self {
        Self {
            files: BTreeMap::new(),
            claude_dedup: BTreeMap::new(),
            tz,
            dirty: false,
            bytes_read: 0,
        }
    }

    fn rebuild_claude_dedup(&mut self) {
        self.claude_dedup.clear();
        for state in self.files.values() {
            let SourceKind::Claude { account } = &state.kind else {
                continue;
            };
            for (id, msg) in &state.claude_msgs {
                let key = (account.clone(), id.clone());
                self.claude_dedup
                    .entry(key)
                    .and_modify(|existing| keep_larger_msg(existing, msg.clone()))
                    .or_insert_with(|| msg.clone());
            }
        }
    }

    pub fn scan(&mut self, sources: &Sources) -> UsageStats {
        let discovered = discover_files(sources);
        let before_len = self.files.len();
        let mut changed = false;
        self.files
            .retain(|path, state| discovered.get(path).is_some_and(|kind| *kind == state.kind));
        if self.files.len() != before_len {
            changed = true;
        }
        for (path, kind) in discovered {
            let updated = match &kind {
                SourceKind::Claude { .. } | SourceKind::Codex | SourceKind::AgyTranscript => {
                    self.scan_jsonl(path, kind)
                }
                SourceKind::AgyFallback => self.scan_agy_fallback(path, kind),
            };
            changed |= updated;
        }
        if changed {
            self.dirty = true;
            self.rebuild_claude_dedup();
        }
        self.build_stats(now_unix_secs())
    }

    fn scan_jsonl(&mut self, path: PathBuf, kind: SourceKind) -> bool {
        let Ok(meta) = fs::metadata(&path) else {
            return false;
        };
        let len = meta.len();
        let mtime = meta.modified().map(system_time_unix_secs).unwrap_or(0);
        let reset = match self.files.get(&path) {
            Some(existing) if existing.kind == kind => {
                if existing.offset == len {
                    return false;
                }
                len < existing.offset
            }
            _ => true,
        };
        let entry = self
            .files
            .entry(path.clone())
            .or_insert_with(|| FileState::new(kind.clone()));
        if reset {
            *entry = FileState::new(kind);
        }
        let start_offset = entry.offset;
        if len > start_offset
            && let Ok(mut file) = File::open(&path)
            && file.seek(SeekFrom::Start(start_offset)).is_ok()
        {
            let mut reader = BufReader::new(file);
            let mut pos = start_offset;
            let mut buf = String::new();
            loop {
                buf.clear();
                let Ok(read) = reader.read_line(&mut buf) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                self.bytes_read = self.bytes_read.saturating_add(read as u64);
                let has_newline = buf.ends_with('\n');
                let trimmed = buf.trim();
                if trimmed.is_empty() {
                    if has_newline {
                        pos += read as u64;
                    }
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(value) => {
                        match entry.kind {
                            SourceKind::Claude { .. } => {
                                ingest_claude_line(entry, &value, mtime, &self.tz);
                            }
                            SourceKind::Codex => {
                                ingest_codex_line(entry, &value, mtime, &self.tz);
                            }
                            SourceKind::AgyTranscript => {
                                ingest_agy_line(entry, &value, mtime, &self.tz);
                            }
                            SourceKind::AgyFallback => {}
                        }
                        pos += read as u64;
                    }
                    Err(_) => {
                        if has_newline {
                            pos += read as u64;
                        } else {
                            break;
                        }
                    }
                }
            }
            entry.offset = pos;
        }
        entry.mtime = mtime;
        true
    }

    fn scan_agy_fallback(&mut self, path: PathBuf, kind: SourceKind) -> bool {
        let Ok(meta) = fs::metadata(&path) else {
            return false;
        };
        let mut effective_mtime = meta.modified().map(system_time_unix_secs).unwrap_or(0);
        let wal_path = PathBuf::from(format!("{}-wal", path.display()));
        if let Ok(wal_meta) = fs::metadata(&wal_path)
            && let Ok(wal_mod) = wal_meta.modified()
        {
            effective_mtime = effective_mtime.max(system_time_unix_secs(wal_mod));
        }
        let created = meta
            .created()
            .map(system_time_unix_secs)
            .unwrap_or(effective_mtime)
            .min(effective_mtime);
        if let Some(existing) = self.files.get(&path)
            && existing.kind == kind
            && existing.mtime == effective_mtime
        {
            return false;
        }
        let is_new = !self.files.contains_key(&path);
        let entry = self
            .files
            .entry(path)
            .or_insert_with(|| FileState::new(kind));
        entry.model = Some(String::new());
        if is_new {
            let (day, hour, weekday) = self.tz.local_bucket(created);
            entry.first_ts = Some(created);
            entry.task_bucket = Some((day, hour, weekday));
            entry.bucket_mut(day, hour, weekday, "").tasks = 1;
            entry.task_committed = true;
            if effective_mtime > created {
                let span = (effective_mtime - created).min(MAX_GAP_SECS);
                entry.add_span(effective_mtime - span, effective_mtime, &self.tz);
            }
            entry.last_ts = Some(effective_mtime);
            entry.mtime = effective_mtime;
        } else {
            if effective_mtime > entry.mtime {
                let dt = effective_mtime - entry.mtime;
                if dt <= MAX_GAP_SECS {
                    entry.add_span(entry.mtime, effective_mtime, &self.tz);
                }
            }
            entry.last_ts = Some(effective_mtime);
            entry.mtime = effective_mtime;
        }
        true
    }

    fn build_stats(&self, now_secs: i64) -> UsageStats {
        type AggKey = (i32, u8, u8, Agent, Option<String>, String);
        let mut agg: BTreeMap<AggKey, BucketAcc> = BTreeMap::new();
        for state in self.files.values() {
            let agent = state.kind.agent();
            let account = state.kind.account().map(str::to_owned);
            for (k, acc) in &state.buckets {
                agg.entry((
                    k.day,
                    k.hour,
                    k.weekday,
                    agent,
                    account.clone(),
                    k.model.clone(),
                ))
                .or_default()
                .merge(acc);
            }
            if !state.task_committed
                && let Some((day, hour, weekday)) = state.task_bucket
            {
                let model = state.model.clone().unwrap_or_default();
                let entry = agg
                    .entry((day, hour, weekday, agent, account.clone(), model))
                    .or_default();
                entry.tasks = entry.tasks.saturating_add(1);
            }
            if !state.pending_secs.is_empty() {
                let model = state.model.clone().unwrap_or_default();
                for &(day, hour, weekday, secs) in &state.pending_secs {
                    let entry = agg
                        .entry((day, hour, weekday, agent, account.clone(), model.clone()))
                        .or_default();
                    entry.agent_secs = entry.agent_secs.saturating_add(secs);
                }
            }
        }
        for ((account, _), msg) in &self.claude_dedup {
            let entry = agg
                .entry((
                    msg.day,
                    msg.hour,
                    msg.weekday,
                    Agent::Claude,
                    Some(account.clone()),
                    msg.model.clone(),
                ))
                .or_default();
            entry.add_tokens(msg.input, msg.cached_input, msg.output);
            entry.turns = entry.turns.saturating_add(1);
        }
        let rows: Vec<Row> = agg
            .into_iter()
            .map(|((day, hour, weekday, agent, account, model), acc)| Row {
                day,
                hour,
                weekday,
                agent,
                account,
                model,
                input: acc.input,
                cached_input: acc.cached_input,
                output: acc.output,
                turns: acc.turns,
                tasks: acc.tasks,
                agent_secs: acc.agent_secs,
            })
            .collect();
        UsageStats {
            rows: rows.into(),
            today: self.tz.local_day(now_secs),
        }
    }
}

fn ingest_claude_line(state: &mut FileState, value: &Value, fallback_ts: i64, tz: &Tz) {
    let ts = value
        .get("timestamp")
        .and_then(parse_timestamp_secs)
        .or(state.last_ts)
        .unwrap_or(fallback_ts);
    if let Some(model) = value
        .get("message")
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        state.set_model(model.to_owned());
    }
    if value.get("timestamp").is_some() || value.get("message").is_some() {
        state.record_timestamp(ts, tz);
    }
    let Some(message) = value.get("message").and_then(Value::as_object) else {
        return;
    };
    let Some(usage) = message.get("usage").and_then(Value::as_object) else {
        return;
    };
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_creation = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_input = cache_read.saturating_add(cache_creation);
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.model.clone())
        .unwrap_or_default();
    let (day, hour, weekday) = tz.local_bucket(ts);
    if let Some(id) = message
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let candidate = ClaudeMsg {
            day,
            hour,
            weekday,
            model,
            input,
            cached_input,
            output,
        };
        state
            .claude_msgs
            .entry(id.to_owned())
            .and_modify(|existing| keep_larger_msg(existing, candidate.clone()))
            .or_insert(candidate);
        return;
    }
    let acc = state.bucket_mut(day, hour, weekday, &model);
    acc.add_tokens(input, cached_input, output);
    acc.turns = acc.turns.saturating_add(1);
}

fn ingest_codex_line(state: &mut FileState, value: &Value, fallback_ts: i64, tz: &Tz) {
    let ts = value
        .get("timestamp")
        .and_then(parse_timestamp_secs)
        .or_else(|| {
            value
                .get("payload")
                .and_then(|p| p.get("timestamp"))
                .and_then(parse_timestamp_secs)
        })
        .or(state.last_ts)
        .unwrap_or(fallback_ts);
    let line_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    let payload = value.get("payload");
    match line_type {
        "session_meta" => {
            if let Some(model) = payload.and_then(|p| {
                p.get("model").and_then(Value::as_str).or_else(|| {
                    p.get("base_instructions")
                        .and_then(|b| b.get("provenance"))
                        .and_then(|pr| pr.get("model"))
                        .and_then(Value::as_str)
                })
            }) {
                state.set_model(model.to_owned());
            }
        }
        "turn_context" => {
            if let Some(model) = payload.and_then(|p| {
                p.get("model").and_then(Value::as_str).or_else(|| {
                    p.get("collaboration_mode")
                        .and_then(|c| c.get("settings"))
                        .and_then(|s| s.get("model"))
                        .and_then(Value::as_str)
                })
            }) {
                state.set_model(model.to_owned());
            }
        }
        _ => {}
    }
    state.record_timestamp(ts, tz);

    let is_token_count = line_type == "token_count"
        || (line_type == "event_msg"
            && payload.and_then(|p| p.get("type")).and_then(Value::as_str) == Some("token_count"));
    if !is_token_count {
        return;
    }
    let usage = payload
        .and_then(|p| p.get("info"))
        .and_then(|i| i.get("total_token_usage"))
        .or_else(|| payload.and_then(|p| p.get("total_token_usage")))
        .or_else(|| value.get("total_token_usage"))
        .and_then(Value::as_object);
    let Some(usage) = usage else {
        return;
    };
    let totals = CodexTotals {
        input: usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cached: usage
            .get("cached_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write: usage
            .get("cache_write_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output: usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    let prev = state
        .codex_totals
        .filter(|p| totals.input >= p.input && totals.output >= p.output)
        .unwrap_or(CodexTotals {
            input: 0,
            cached: 0,
            cache_write: 0,
            output: 0,
        });
    state.codex_totals = Some(totals);
    let d_raw_input = totals.input.saturating_sub(prev.input);
    let d_cached_read = totals.cached.saturating_sub(prev.cached);
    let d_cache_write = totals.cache_write.saturating_sub(prev.cache_write);
    let d_output = totals.output.saturating_sub(prev.output);
    let d_input = d_raw_input.saturating_sub(d_cached_read);
    let d_cached = d_cached_read.saturating_add(d_cache_write);
    if d_input == 0 && d_cached == 0 && d_output == 0 {
        return;
    }
    let model = state.model.clone().unwrap_or_default();
    let (day, hour, weekday) = tz.local_bucket(ts);
    let acc = state.bucket_mut(day, hour, weekday, &model);
    acc.add_tokens(d_input, d_cached, d_output);
    acc.turns = acc.turns.saturating_add(1);
}

fn ingest_agy_line(state: &mut FileState, value: &Value, fallback_ts: i64, tz: &Tz) {
    let ts = value
        .get("created_at")
        .and_then(parse_timestamp_secs)
        .or(state.last_ts)
        .unwrap_or(fallback_ts);
    if let Some(model) = value
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        state.set_model(model.to_owned());
    }
    if value.get("created_at").is_some() {
        state.record_timestamp(ts, tz);
    }
    let input = value.get("input_tokens").and_then(Value::as_u64);
    let cached = value.get("cache_read_tokens").and_then(Value::as_u64);
    let output = value.get("output_tokens").and_then(Value::as_u64);
    if input.is_none() && cached.is_none() && output.is_none() {
        return;
    }
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| state.model.clone())
        .unwrap_or_default();
    let (day, hour, weekday) = tz.local_bucket(ts);
    let acc = state.bucket_mut(day, hour, weekday, &model);
    acc.add_tokens(input.unwrap_or(0), cached.unwrap_or(0), output.unwrap_or(0));
    acc.turns = acc.turns.saturating_add(1);
}

fn discover_files(sources: &Sources) -> BTreeMap<PathBuf, SourceKind> {
    let mut out = BTreeMap::new();
    for (account, dir) in &sources.claude {
        let projects = dir.join("projects");
        if projects.is_dir() {
            collect_jsonl(
                &projects,
                &SourceKind::Claude {
                    account: account.clone(),
                },
                &mut out,
            );
        }
    }
    if let Some(codex_root) = &sources.codex {
        let sessions = codex_root.join("sessions");
        let target = if sessions.is_dir() {
            Some(sessions)
        } else if codex_root.file_name().and_then(|n| n.to_str()) == Some("sessions")
            && codex_root.is_dir()
        {
            Some(codex_root.clone())
        } else {
            None
        };
        if let Some(dir) = target {
            collect_jsonl(&dir, &SourceKind::Codex, &mut out);
        }
    }
    if let Some(agy_root) = &sources.agy
        && agy_root.is_dir()
    {
        let mut transcript_ids = HashSet::new();
        let brain = agy_root.join("brain");
        if brain.is_dir()
            && let Ok(entries) = fs::read_dir(&brain)
        {
            for entry in entries.flatten() {
                let conv_dir = entry.path();
                if !conv_dir.is_dir() {
                    continue;
                }
                let transcript = conv_dir.join(".system_generated/logs/transcript.jsonl");
                if transcript.is_file() {
                    if let Some(id) = conv_dir.file_name().and_then(|n| n.to_str()) {
                        transcript_ids.insert(id.to_owned());
                    }
                    out.insert(transcript, SourceKind::AgyTranscript);
                }
            }
        }
        let convs = agy_root.join("conversations");
        if convs.is_dir()
            && let Ok(entries) = fs::read_dir(&convs)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.')
                    || name.ends_with("-wal")
                    || name.ends_with("-shm")
                    || name.ends_with("-journal")
                    || name.ends_with(".tmp")
                {
                    continue;
                }
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if !stem.is_empty() && transcript_ids.contains(stem) {
                    continue;
                }
                out.insert(path, SourceKind::AgyFallback);
            }
        }
    }
    out
}

fn collect_jsonl(dir: &Path, kind: &SourceKind, out: &mut BTreeMap<PathBuf, SourceKind>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl(&path, kind, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") && path.is_file() {
            out.insert(path, kind.clone());
        }
    }
}

struct WorkerState {
    stop: bool,
    pending: bool,
    scanned: bool,
    snapshot: UsageStats,
}

pub struct Handle {
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn snapshot(&self) -> UsageStats {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot
            .clone()
    }

    pub fn ready(&self) -> bool {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .scanned
    }

    pub fn wake(&self) {
        let mut guard = self
            .shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pending = true;
        self.shared.1.notify_one();
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        {
            let mut guard = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.stop = true;
            self.shared.1.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn spawn(sources: Sources, cache_path: PathBuf, waker: Waker) -> Handle {
    let shared = Arc::new((
        Mutex::new(WorkerState {
            stop: false,
            pending: false,
            scanned: false,
            snapshot: UsageStats::default(),
        }),
        Condvar::new(),
    ));
    let bg = shared.clone();
    let use_cache = !cache_path.as_os_str().is_empty();
    let thread = thread::Builder::new()
        .name("usage-index".into())
        .spawn(move || {
            let mut index: Option<Index> = None;
            loop {
                {
                    let mut guard =
                        bg.0.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    while !guard.pending && !guard.stop {
                        guard =
                            bg.1.wait(guard)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                    if guard.stop {
                        return;
                    }
                    guard.pending = false;
                }
                let idx = index.get_or_insert_with(|| {
                    if use_cache {
                        Index::load(&cache_path)
                    } else {
                        Index::new()
                    }
                });
                let stats = idx.scan(&sources);
                if use_cache && (idx.dirty || !cache_path.exists()) {
                    let _ = idx.save(&cache_path);
                }
                let should_wake = {
                    let mut guard =
                        bg.0.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if guard.stop {
                        return;
                    }
                    guard.snapshot = stats;
                    guard.scanned = true;
                    true
                };
                if should_wake {
                    waker.wake();
                }
            }
        })
        .ok();
    Handle { shared, thread }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    static NEXT_TMP: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mod-usage-index-{tag}-{}-{}",
            std::process::id(),
            NEXT_TMP.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scans_claude_codex_and_agy_with_dedup_deltas_and_gap_cap() {
        let root = temp_dir("all-sources");
        let claude_dir = root.join("claude-work");
        let claude_proj = claude_dir.join("projects/demo");
        fs::create_dir_all(&claude_proj).unwrap();
        let claude_file = claude_proj.join("s1.jsonl");
        let claude_lines = [
            serde_json::json!({
                "timestamp": "2026-11-23T10:00:00Z",
                "type": "user",
                "message": {"role": "user", "content": "hi"}
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T10:02:00Z",
                "type": "assistant",
                "message": {
                    "id": "msg_1",
                    "model": "claude-sonnet-4-6",
                    "usage": {
                        "input_tokens": 100,
                        "cache_read_input_tokens": 40,
                        "cache_creation_input_tokens": 10,
                        "output_tokens": 30
                    }
                }
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T10:02:05Z",
                "type": "assistant",
                "message": {
                    "id": "msg_1",
                    "model": "claude-sonnet-4-6",
                    "usage": {
                        "input_tokens": 100,
                        "cache_read_input_tokens": 40,
                        "cache_creation_input_tokens": 10,
                        "output_tokens": 30
                    }
                }
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T10:12:05Z",
                "type": "assistant",
                "message": {
                    "id": "msg_2",
                    "model": "claude-sonnet-4-6",
                    "usage": {
                        "input_tokens": 20,
                        "cache_read_input_tokens": 5,
                        "output_tokens": 15
                    }
                }
            }),
        ];
        fs::write(
            &claude_file,
            claude_lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();

        let codex_dir = root.join("codex");
        let codex_sess = codex_dir.join("sessions/2026/11/23");
        fs::create_dir_all(&codex_sess).unwrap();
        let codex_file = codex_sess.join("rollout-1.jsonl");
        let codex_lines = [
            serde_json::json!({
                "timestamp": "2026-11-23T11:00:00Z",
                "type": "session_meta",
                "payload": {"id": "c1"}
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T11:01:00Z",
                "type": "turn_context",
                "payload": {"model": "gpt-5.4"}
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T11:01:30Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 500,
                            "cached_input_tokens": 200,
                            "output_tokens": 50
                        }
                    }
                }
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T11:02:00Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 500,
                            "cached_input_tokens": 200,
                            "output_tokens": 50
                        }
                    }
                }
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T11:03:00Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 800,
                            "cached_input_tokens": 350,
                            "cache_write_input_tokens": 10,
                            "output_tokens": 90
                        }
                    }
                }
            }),
        ];
        fs::write(
            &codex_file,
            codex_lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();

        let agy_root = root.join("agy");
        let agy_conv = agy_root.join("conversations");
        fs::create_dir_all(&agy_conv).unwrap();
        fs::write(agy_conv.join("conv-1.db"), b"fake-db").unwrap();
        fs::write(agy_conv.join("conv-1.db-wal"), b"wal").unwrap();
        fs::write(agy_conv.join("conv-1.db-shm"), b"shm").unwrap();

        let sources = Sources {
            claude: vec![("work".into(), claude_dir)],
            codex: Some(codex_dir),
            agy: Some(agy_root),
        };
        let mut index = Index::with_tz(Tz::fixed(3600));
        let stats = index.scan(&sources);

        let claude_row = stats
            .rows
            .iter()
            .find(|r| r.agent == Agent::Claude)
            .expect("claude row");
        assert_eq!(claude_row.account.as_deref(), Some("work"));
        assert_eq!(claude_row.model, "claude-sonnet-4-6");
        assert_eq!(claude_row.day, 20780);
        assert_eq!(claude_row.hour, 11);
        assert_eq!(claude_row.weekday, 0);
        assert_eq!(claude_row.input, Some(120));
        assert_eq!(claude_row.cached_input, Some(55));
        assert_eq!(claude_row.output, Some(45));
        assert_eq!(claude_row.turns, 2);
        assert_eq!(claude_row.tasks, 1);
        assert_eq!(claude_row.agent_secs, 125);

        let codex_row = stats
            .rows
            .iter()
            .find(|r| r.agent == Agent::Codex)
            .expect("codex row");
        assert_eq!(codex_row.account, None);
        assert_eq!(codex_row.model, "gpt-5.4");
        assert_eq!(codex_row.hour, 12);
        assert_eq!(codex_row.input, Some(450));
        assert_eq!(codex_row.cached_input, Some(360));
        assert_eq!(codex_row.output, Some(90));
        assert_eq!(codex_row.turns, 2);
        assert_eq!(codex_row.tasks, 1);
        assert_eq!(codex_row.agent_secs, 180);

        let agy_row = stats
            .rows
            .iter()
            .find(|r| r.agent == Agent::Agy)
            .expect("agy row");
        assert_eq!(agy_row.account, None);
        assert_eq!(agy_row.input, None);
        assert_eq!(agy_row.cached_input, None);
        assert_eq!(agy_row.output, None);
        assert_eq!(agy_row.tasks, 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn claude_dedup_is_global_per_account_keeps_larger_usage_and_coherently_resets() {
        let root = temp_dir("claude-global-dedup");
        let work_dir = root.join("claude-work");
        let other_dir = root.join("claude-other");
        let p1 = work_dir.join("projects/a");
        let p2 = work_dir.join("projects/b");
        let p3 = other_dir.join("projects/c");
        fs::create_dir_all(&p1).unwrap();
        fs::create_dir_all(&p2).unwrap();
        fs::create_dir_all(&p3).unwrap();

        let f1 = p1.join("s1.jsonl");
        let f2 = p2.join("s2.jsonl");
        let f3 = p3.join("s3.jsonl");
        let msg_small = serde_json::json!({
            "timestamp": "2026-11-23T10:00:00Z",
            "message": {
                "id": "shared_id",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 100, "output_tokens": 10}
            }
        })
        .to_string()
            + "\n";
        let msg_large = serde_json::json!({
            "timestamp": "2026-11-23T10:00:10Z",
            "message": {
                "id": "shared_id",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 100, "output_tokens": 80}
            }
        })
        .to_string()
            + "\n";
        fs::write(&f1, &msg_small).unwrap();
        fs::write(&f2, &msg_large).unwrap();
        fs::write(&f3, &msg_small).unwrap();

        let sources = Sources {
            claude: vec![("work".into(), work_dir), ("other".into(), other_dir)],
            codex: None,
            agy: None,
        };
        let mut index = Index::with_tz(Tz::fixed(0));
        let s1 = index.scan(&sources);
        let work = s1
            .rows
            .iter()
            .find(|r| r.account.as_deref() == Some("work"))
            .unwrap();
        let other = s1
            .rows
            .iter()
            .find(|r| r.account.as_deref() == Some("other"))
            .unwrap();
        assert_eq!(work.turns, 1);
        assert_eq!(work.output, Some(80));
        assert_eq!(other.turns, 1);
        assert_eq!(other.output, Some(10));

        let msg_bigger = serde_json::json!({
            "timestamp": "2026-11-23T10:00:20Z",
            "message": {
                "id": "shared_id",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 100, "output_tokens": 150}
            }
        })
        .to_string()
            + "\n";
        OpenOptions::new()
            .append(true)
            .open(&f1)
            .unwrap()
            .write_all(msg_bigger.as_bytes())
            .unwrap();

        let cache_file = root.join("usage-index.json");
        let s2 = index.scan(&sources);
        let work2 = s2
            .rows
            .iter()
            .find(|r| r.account.as_deref() == Some("work"))
            .unwrap();
        assert_eq!(work2.turns, 1);
        assert_eq!(work2.output, Some(150));

        index.save(&cache_file).unwrap();
        let mut reloaded = Index {
            files: cache::load_files(&cache_file, index.tz.signature()).unwrap(),
            claude_dedup: BTreeMap::new(),
            tz: Tz::fixed(0),
            dirty: false,
            bytes_read: 0,
        };
        reloaded.rebuild_claude_dedup();
        let s_reloaded = reloaded.scan(&sources);
        let work_reloaded = s_reloaded
            .rows
            .iter()
            .find(|r| r.account.as_deref() == Some("work"))
            .unwrap();
        assert_eq!(work_reloaded.turns, 1);
        assert_eq!(work_reloaded.output, Some(150));

        fs::write(&f1, "").unwrap();
        let s3 = reloaded.scan(&sources);
        let work3 = s3
            .rows
            .iter()
            .find(|r| r.account.as_deref() == Some("work"))
            .unwrap();
        assert_eq!(work3.turns, 1);
        assert_eq!(work3.output, Some(80));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn partial_trailing_line_is_not_lost_or_duplicated() {
        let root = temp_dir("partial-line");
        let claude_dir = root.join("claude");
        let proj = claude_dir.join("projects/p");
        fs::create_dir_all(&proj).unwrap();
        let file = proj.join("s.jsonl");
        let full = serde_json::json!({
            "timestamp": "2026-11-23T10:00:00Z",
            "message": {
                "id": "m_half",
                "model": "claude-sonnet-4-6",
                "usage": {"input_tokens": 42, "output_tokens": 11}
            }
        })
        .to_string();
        let split = full.len() / 2;
        fs::write(&file, &full[..split]).unwrap();

        let sources = Sources {
            claude: vec![("main".into(), claude_dir)],
            codex: None,
            agy: None,
        };
        let mut index = Index::with_tz(Tz::fixed(0));
        let s1 = index.scan(&sources);
        assert!(s1.rows.is_empty());

        let mut f = OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(&full.as_bytes()[split..]).unwrap();
        f.write_all(b"\n").unwrap();

        let s2 = index.scan(&sources);
        assert_eq!(s2.rows.len(), 1);
        assert_eq!(s2.rows[0].turns, 1);
        assert_eq!(s2.rows[0].input, Some(42));
        assert_eq!(s2.rows[0].output, Some(11));

        let bytes_after = index.bytes_read;
        let s3 = index.scan(&sources);
        assert_eq!(s3.rows, s2.rows);
        assert_eq!(index.bytes_read, bytes_after);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn incremental_scan_reads_only_appended_bytes_and_resets_when_shrunk() {
        let root = temp_dir("incremental");
        let claude_dir = root.join("claude");
        let proj = claude_dir.join("projects/p");
        fs::create_dir_all(&proj).unwrap();
        let file = proj.join("s.jsonl");
        let first = serde_json::json!({
            "timestamp": "2026-11-23T10:00:00Z",
            "message": {
                "id": "m1",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 10, "output_tokens": 5}
            }
        })
        .to_string()
            + "\n";
        fs::write(&file, &first).unwrap();

        let sources = Sources {
            claude: vec![("main".into(), claude_dir)],
            codex: None,
            agy: None,
        };
        let mut index = Index::with_tz(Tz::fixed(0));
        let s1 = index.scan(&sources);
        assert_eq!(s1.rows[0].input, Some(10));
        assert_eq!(index.bytes_read, first.len() as u64);

        index.files.get_mut(&file).unwrap().mtime -= 60;
        let s1_touched = index.scan(&sources);
        assert_eq!(s1_touched.rows, s1.rows);
        assert_eq!(index.bytes_read, first.len() as u64);

        let second = serde_json::json!({
            "timestamp": "2026-11-23T10:01:00Z",
            "message": {
                "id": "m2",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 25, "output_tokens": 7}
            }
        })
        .to_string()
            + "\n";
        OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(second.as_bytes())
            .unwrap();

        let s2 = index.scan(&sources);
        assert_eq!(s2.rows[0].input, Some(35));
        assert_eq!(s2.rows[0].output, Some(12));
        assert_eq!(s2.rows[0].turns, 2);
        assert_eq!(s2.rows[0].agent_secs, 60);
        assert_eq!(index.bytes_read, (first.len() + second.len()) as u64);

        let cache_file = root.join("usage-index.json");
        index.save(&cache_file).unwrap();
        let mut reloaded = Index {
            files: cache::load_files(&cache_file, index.tz.signature()).unwrap(),
            claude_dedup: BTreeMap::new(),
            tz: Tz::fixed(0),
            dirty: false,
            bytes_read: 0,
        };
        reloaded.rebuild_claude_dedup();
        let s_cached = reloaded.scan(&sources);
        assert_eq!(s_cached.rows, s2.rows);
        assert_eq!(reloaded.bytes_read, 0);

        let smaller = serde_json::json!({
            "timestamp": "2026-11-23T10:05:00Z",
            "message": {
                "id": "m9",
                "model": "claude-opus-4-6",
                "usage": {"input_tokens": 3, "output_tokens": 1}
            }
        })
        .to_string()
            + "\n";
        assert!(smaller.len() < first.len() + second.len());
        fs::write(&file, &smaller).unwrap();

        let s3 = reloaded.scan(&sources);
        assert_eq!(s3.rows[0].input, Some(3));
        assert_eq!(s3.rows[0].output, Some(1));
        assert_eq!(s3.rows[0].turns, 1);
        assert_eq!(s3.rows[0].tasks, 1);
        assert_eq!(reloaded.bytes_read, smaller.len() as u64);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn codex_incremental_scan_reads_only_appended_delta() {
        let root = temp_dir("codex-inc");
        let codex_dir = root.join("codex");
        let sess = codex_dir.join("sessions/2026/11/23");
        fs::create_dir_all(&sess).unwrap();
        let file = sess.join("r.jsonl");
        let part1 = [
            serde_json::json!({
                "timestamp": "2026-11-23T14:00:00Z",
                "type": "turn_context",
                "payload": {"model": "gpt-5.4"}
            }),
            serde_json::json!({
                "timestamp": "2026-11-23T14:01:00Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 400,
                            "cached_input_tokens": 100,
                            "output_tokens": 40
                        }
                    }
                }
            }),
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
            + "\n";
        fs::write(&file, &part1).unwrap();

        let sources = Sources {
            claude: Vec::new(),
            codex: Some(codex_dir),
            agy: None,
        };
        let mut index = Index::with_tz(Tz::fixed(0));
        let s1 = index.scan(&sources);
        assert_eq!(s1.rows[0].input, Some(300));
        assert_eq!(s1.rows[0].cached_input, Some(100));
        assert_eq!(s1.rows[0].output, Some(40));
        assert_eq!(s1.rows[0].turns, 1);
        assert_eq!(index.bytes_read, part1.len() as u64);

        let part2 = serde_json::json!({
            "timestamp": "2026-11-23T14:02:00Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": 650,
                        "cached_input_tokens": 200,
                        "output_tokens": 90
                    }
                }
            }
        })
        .to_string()
            + "\n";
        OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(part2.as_bytes())
            .unwrap();

        let s2 = index.scan(&sources);
        assert_eq!(s2.rows[0].input, Some(450));
        assert_eq!(s2.rows[0].cached_input, Some(200));
        assert_eq!(s2.rows[0].output, Some(90));
        assert_eq!(s2.rows[0].turns, 2);
        assert_eq!(s2.rows[0].agent_secs, 120);
        assert_eq!(index.bytes_read, (part1.len() + part2.len()) as u64);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn agy_reads_transcript_tokens_incrementally_and_uses_conversations_as_fallback() {
        let root = temp_dir("agy-transcript");
        let agy_root = root.join("agy");
        let logs = agy_root.join("brain/conv-a/.system_generated/logs");
        let convs = agy_root.join("conversations");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(&convs).unwrap();

        fs::write(convs.join("conv-a.db"), b"db-with-transcript").unwrap();
        fs::write(convs.join("conv-b.db"), b"db-fallback-only").unwrap();

        let transcript = logs.join("transcript.jsonl");
        let part1 = [
            serde_json::json!({
                "type": "USER_INPUT",
                "created_at": "2026-11-23T09:00:00Z",
                "step_index": 0
            }),
            serde_json::json!({
                "type": "PLANNER_RESPONSE",
                "created_at": "2026-11-23T09:01:00Z",
                "model": "gemini-3-pro",
                "input_tokens": 1200,
                "cache_read_tokens": 800,
                "output_tokens": 250,
                "step_index": 1
            }),
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
            + "\n";
        fs::write(&transcript, &part1).unwrap();

        let sources = Sources {
            claude: Vec::new(),
            codex: None,
            agy: Some(agy_root),
        };
        let mut index = Index::with_tz(Tz::fixed(0));
        let s1 = index.scan(&sources);
        let tr_row = s1
            .rows
            .iter()
            .find(|r| r.model == "gemini-3-pro")
            .expect("transcript row");
        assert_eq!(tr_row.agent, Agent::Agy);
        assert_eq!(tr_row.account, None);
        assert_eq!(tr_row.input, Some(1200));
        assert_eq!(tr_row.cached_input, Some(800));
        assert_eq!(tr_row.output, Some(250));
        assert_eq!(tr_row.turns, 1);
        assert_eq!(tr_row.tasks, 1);
        assert_eq!(tr_row.agent_secs, 60);

        let fb_row = s1
            .rows
            .iter()
            .find(|r| r.model.is_empty())
            .expect("fallback row");
        assert_eq!(fb_row.agent, Agent::Agy);
        assert_eq!(fb_row.input, None);
        assert_eq!(fb_row.cached_input, None);
        assert_eq!(fb_row.output, None);
        assert_eq!(fb_row.tasks, 1);

        let part2 = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-23T09:02:30Z",
            "model": "gemini-3-pro",
            "input_tokens": 300,
            "cache_read_tokens": 200,
            "output_tokens": 50,
            "step_index": 2
        })
        .to_string()
            + "\n";
        OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap()
            .write_all(part2.as_bytes())
            .unwrap();

        let s2 = index.scan(&sources);
        let tr_row2 = s2.rows.iter().find(|r| r.model == "gemini-3-pro").unwrap();
        assert_eq!(tr_row2.input, Some(1500));
        assert_eq!(tr_row2.cached_input, Some(1000));
        assert_eq!(tr_row2.output, Some(300));
        assert_eq!(tr_row2.turns, 2);
        assert_eq!(tr_row2.tasks, 1);
        assert_eq!(tr_row2.agent_secs, 150);
        assert_eq!(index.bytes_read, (part1.len() + part2.len()) as u64);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tzif_v2_posix_footer_applies_dst_after_last_transition() {
        let mut blob = Vec::new();
        let write_header = |out: &mut Vec<u8>, timecnt: u32, typecnt: u32, charcnt: u32| {
            out.extend_from_slice(b"TZif2");
            out.extend_from_slice(&[0u8; 15]);
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&timecnt.to_be_bytes());
            out.extend_from_slice(&typecnt.to_be_bytes());
            out.extend_from_slice(&charcnt.to_be_bytes());
        };
        write_header(&mut blob, 0, 1, 4);
        blob.extend_from_slice(&3600i32.to_be_bytes());
        blob.push(0);
        blob.push(0);
        blob.extend_from_slice(b"CET\0");

        write_header(&mut blob, 1, 1, 4);
        let old_transition = tz::parse_iso8601("2020-01-01T00:00:00Z").unwrap();
        blob.extend_from_slice(&old_transition.to_be_bytes());
        blob.push(0);
        blob.extend_from_slice(&3600i32.to_be_bytes());
        blob.push(0);
        blob.push(0);
        blob.extend_from_slice(b"CET\0");
        blob.extend_from_slice(b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");

        let madrid = tz::parse_tzif(&blob).expect("valid synthetic TZif v2");
        let winter = tz::parse_iso8601("2040-01-15T12:00:00Z").unwrap();
        let summer = tz::parse_iso8601("2040-07-15T12:00:00Z").unwrap();
        let before_spring = tz::parse_iso8601("2040-03-25T00:59:59Z").unwrap();
        let at_spring = tz::parse_iso8601("2040-03-25T01:00:00Z").unwrap();
        let before_autumn = tz::parse_iso8601("2040-10-28T00:59:59Z").unwrap();
        let at_autumn = tz::parse_iso8601("2040-10-28T01:00:00Z").unwrap();

        assert_eq!(madrid.offset_secs(winter), 3600);
        assert_eq!(madrid.offset_secs(summer), 7200);
        assert_eq!(madrid.offset_secs(before_spring), 3600);
        assert_eq!(madrid.offset_secs(at_spring), 7200);
        assert_eq!(madrid.offset_secs(before_autumn), 7200);
        assert_eq!(madrid.offset_secs(at_autumn), 3600);
        assert_eq!(madrid.local_bucket(winter).1, 13);
        assert_eq!(madrid.local_bucket(summer).1, 14);
    }

    #[test]
    fn spawn_reads_nothing_until_first_wake_and_persists_cache() {
        let root = temp_dir("lazy-spawn");
        let claude_dir = root.join("claude");
        let proj = claude_dir.join("projects/p");
        fs::create_dir_all(&proj).unwrap();
        let file = proj.join("s.jsonl");
        fs::write(
            &file,
            serde_json::json!({
                "timestamp": "2026-11-23T12:00:00Z",
                "message": {
                    "id": "m1",
                    "model": "claude-haiku-4-5",
                    "usage": {"input_tokens": 7, "output_tokens": 2}
                }
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        let cache_file = root.join("state/usage-index.json");
        let (tx, rx) = mpsc::channel();
        let handle = spawn(
            Sources {
                claude: vec![("acct".into(), claude_dir)],
                codex: None,
                agy: None,
            },
            cache_file.clone(),
            Waker::new(move || {
                let _ = tx.send(());
            }),
        );

        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        assert!(handle.snapshot().rows.is_empty());
        assert!(!cache_file.exists());

        handle.wake();
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let snap = handle.snapshot();
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.rows[0].input, Some(7));
        assert!(cache_file.is_file());

        drop(handle);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn span_splits_across_hour_boundary_and_tz_handles_offsets() {
        let root = temp_dir("hour-split");
        let claude_dir = root.join("claude");
        let proj = claude_dir.join("projects/p");
        fs::create_dir_all(&proj).unwrap();
        fs::write(
            proj.join("s.jsonl"),
            [
                serde_json::json!({
                    "timestamp": "2026-11-23T10:58:00Z",
                    "message": {
                        "id": "a",
                        "model": "claude-sonnet-4-6",
                        "usage": {"input_tokens": 1, "output_tokens": 1}
                    }
                }),
                serde_json::json!({
                    "timestamp": "2026-11-23T11:02:00Z",
                    "message": {
                        "id": "b",
                        "model": "claude-sonnet-4-6",
                        "usage": {"input_tokens": 1, "output_tokens": 1}
                    }
                }),
            ]
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
                + "\n",
        )
        .unwrap();
        let mut index = Index::with_tz(Tz::fixed(0));
        let stats = index.scan(&Sources {
            claude: vec![("a".into(), claude_dir)],
            codex: None,
            agy: None,
        });
        assert_eq!(stats.rows.len(), 2);
        assert_eq!(stats.rows[0].hour, 10);
        assert_eq!(stats.rows[0].agent_secs, 120);
        assert_eq!(stats.rows[0].tasks, 1);
        assert_eq!(stats.rows[1].hour, 11);
        assert_eq!(stats.rows[1].agent_secs, 120);
        assert_eq!(stats.rows[1].tasks, 0);

        assert_eq!(
            tz::parse_iso8601("2026-11-23T12:00:00+02:00"),
            tz::parse_iso8601("2026-11-23T10:00:00.500Z")
        );
        assert_eq!(tz::parse_iso8601("not-a-date"), None);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[ignore]
    fn bench_real_data() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let mut claude = Vec::new();
        let default_claude = home.join(".claude");
        if default_claude.join("projects").is_dir() {
            claude.push(("default".into(), default_claude));
        }
        let codex_dir = home.join(".codex");
        let agy_dir = home.join(".gemini/antigravity-cli");
        let sources = Sources {
            claude,
            codex: codex_dir.is_dir().then_some(codex_dir),
            agy: agy_dir.is_dir().then_some(agy_dir),
        };
        let cache_dir = temp_dir("real-bench");
        let cache_file = cache_dir.join("usage-index.json");

        let t0 = std::time::Instant::now();
        let mut idx = Index::new();
        let s1 = idx.scan(&sources);
        let pass1 = t0.elapsed();
        let bytes1 = idx.bytes_read;
        idx.save(&cache_file).unwrap();
        let save_dur = t0.elapsed() - pass1;

        let t1 = std::time::Instant::now();
        let s2 = idx.scan(&sources);
        let pass2_mem = t1.elapsed();
        let bytes2 = idx.bytes_read - bytes1;

        let t2 = std::time::Instant::now();
        let mut idx_reloaded = Index::load(&cache_file);
        let s3 = idx_reloaded.scan(&sources);
        let pass2_cold_cache = t2.elapsed();

        assert_eq!(s1.rows.len(), s2.rows.len());
        assert_eq!(s1.rows.len(), s3.rows.len());
        println!(
            "files={} rows={} bytes_pass1={} bytes_pass2={} pass1_ms={:.2} save_ms={:.2} pass2_mem_ms={:.2} pass2_cache_ms={:.2}",
            idx.files.len(),
            s1.rows.len(),
            bytes1,
            bytes2,
            pass1.as_secs_f64() * 1000.0,
            save_dur.as_secs_f64() * 1000.0,
            pass2_mem.as_secs_f64() * 1000.0,
            pass2_cold_cache.as_secs_f64() * 1000.0,
        );
        let _ = fs::remove_dir_all(cache_dir);
    }
}
