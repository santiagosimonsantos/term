use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value, json};

use super::{BucketAcc, BucketKey, ClaudeMsg, CodexTotals, FileState, SourceKind};

const CACHE_VERSION: u64 = 2;
static NEXT_TMP_SEQ: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn load_files(path: &Path, expected_tz: &str) -> Option<BTreeMap<PathBuf, FileState>> {
    let bytes = fs::read(path).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    if root.get("version").and_then(Value::as_u64) != Some(CACHE_VERSION) {
        return None;
    }
    if root.get("tz_sig").and_then(Value::as_str) != Some(expected_tz) {
        return None;
    }
    let files_obj = root.get("files").and_then(Value::as_object)?;
    let mut files = BTreeMap::new();
    for (path_str, entry) in files_obj {
        let state = decode_file_state(entry)?;
        files.insert(PathBuf::from(path_str), state);
    }
    Some(files)
}

pub(crate) fn save_files(
    path: &Path,
    tz_sig: &str,
    files: &BTreeMap<PathBuf, FileState>,
) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut map = Map::with_capacity(files.len());
    for (file_path, state) in files {
        map.insert(
            file_path.to_string_lossy().into_owned(),
            encode_file_state(state),
        );
    }
    let doc = json!({
        "version": CACHE_VERSION,
        "tz_sig": tz_sig,
        "files": Value::Object(map),
    });
    let bytes = serde_json::to_vec(&doc).map_err(io::Error::other)?;
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn encode_file_state(state: &FileState) -> Value {
    let (kind_str, account) = match &state.kind {
        SourceKind::Claude { account } => ("claude", Some(account.as_str())),
        SourceKind::Codex => ("codex", None),
        SourceKind::AgyTranscript => ("agy_transcript", None),
        SourceKind::AgyFallback => ("agy_fallback", None),
    };
    let claude_msgs: Vec<Value> = state
        .claude_msgs
        .iter()
        .map(|(id, m)| {
            json!([
                id,
                m.day,
                m.hour,
                m.weekday,
                m.model,
                m.input,
                m.cached_input,
                m.output,
            ])
        })
        .collect();
    let buckets: Vec<Value> = state
        .buckets
        .iter()
        .map(|(k, v)| {
            json!({
                "day": k.day,
                "hour": k.hour,
                "weekday": k.weekday,
                "model": k.model,
                "input": v.input,
                "cached_input": v.cached_input,
                "output": v.output,
                "turns": v.turns,
                "tasks": v.tasks,
                "agent_secs": v.agent_secs,
            })
        })
        .collect();
    let pending_secs: Vec<Value> = state
        .pending_secs
        .iter()
        .map(|&(d, h, w, s)| json!([d, h, w, s]))
        .collect();
    let task_bucket = state.task_bucket.map(|(d, h, w)| json!([d, h, w]));
    let codex_totals = state
        .codex_totals
        .map(|t| json!([t.input, t.cached, t.cache_write, t.output]));
    json!({
        "kind": kind_str,
        "account": account,
        "offset": state.offset,
        "mtime": state.mtime,
        "model": state.model,
        "first_ts": state.first_ts,
        "last_ts": state.last_ts,
        "task_bucket": task_bucket,
        "task_committed": state.task_committed,
        "claude_msgs": claude_msgs,
        "codex_totals": codex_totals,
        "pending_secs": pending_secs,
        "buckets": buckets,
    })
}

fn decode_file_state(v: &Value) -> Option<FileState> {
    let kind = match v.get("kind")?.as_str()? {
        "claude" => SourceKind::Claude {
            account: v.get("account")?.as_str()?.to_owned(),
        },
        "codex" => SourceKind::Codex,
        "agy_transcript" => SourceKind::AgyTranscript,
        "agy_fallback" => SourceKind::AgyFallback,
        _ => return None,
    };
    let offset = v.get("offset")?.as_u64()?;
    let mtime = v.get("mtime")?.as_i64()?;
    let model = match v.get("model") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    let first_ts = match v.get("first_ts") {
        Some(Value::Number(n)) => Some(n.as_i64()?),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    let last_ts = match v.get("last_ts") {
        Some(Value::Number(n)) => Some(n.as_i64()?),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    let task_bucket = match v.get("task_bucket") {
        Some(Value::Array(arr)) if arr.len() == 3 => Some((
            arr[0].as_i64()? as i32,
            arr[1].as_u64()? as u8,
            arr[2].as_u64()? as u8,
        )),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    let task_committed = v
        .get("task_committed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut claude_msgs = BTreeMap::new();
    if let Some(arr) = v.get("claude_msgs").and_then(Value::as_array) {
        for item in arr {
            let tuple = item.as_array()?;
            if tuple.len() != 8 {
                return None;
            }
            claude_msgs.insert(
                tuple[0].as_str()?.to_owned(),
                ClaudeMsg {
                    day: tuple[1].as_i64()? as i32,
                    hour: tuple[2].as_u64()? as u8,
                    weekday: tuple[3].as_u64()? as u8,
                    model: tuple[4].as_str()?.to_owned(),
                    input: tuple[5].as_u64()?,
                    cached_input: tuple[6].as_u64()?,
                    output: tuple[7].as_u64()?,
                },
            );
        }
    }
    let codex_totals = match v.get("codex_totals") {
        Some(Value::Array(arr)) if arr.len() == 4 => Some(CodexTotals {
            input: arr[0].as_u64()?,
            cached: arr[1].as_u64()?,
            cache_write: arr[2].as_u64()?,
            output: arr[3].as_u64()?,
        }),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    let mut pending_secs = Vec::new();
    if let Some(arr) = v.get("pending_secs").and_then(Value::as_array) {
        for item in arr {
            let tuple = item.as_array()?;
            if tuple.len() != 4 {
                return None;
            }
            pending_secs.push((
                tuple[0].as_i64()? as i32,
                tuple[1].as_u64()? as u8,
                tuple[2].as_u64()? as u8,
                tuple[3].as_u64()? as u32,
            ));
        }
    }
    let mut buckets = BTreeMap::new();
    for item in v.get("buckets")?.as_array()? {
        let key = BucketKey {
            day: item.get("day")?.as_i64()? as i32,
            hour: item.get("hour")?.as_u64()? as u8,
            weekday: item.get("weekday")?.as_u64()? as u8,
            model: item.get("model")?.as_str()?.to_owned(),
        };
        let acc = BucketAcc {
            input: item.get("input").and_then(Value::as_u64),
            cached_input: item.get("cached_input").and_then(Value::as_u64),
            output: item.get("output").and_then(Value::as_u64),
            turns: item.get("turns")?.as_u64()? as u32,
            tasks: item.get("tasks")?.as_u64()? as u32,
            agent_secs: item.get("agent_secs")?.as_u64()? as u32,
        };
        buckets.insert(key, acc);
    }
    Some(FileState {
        kind,
        offset,
        mtime,
        model,
        first_ts,
        last_ts,
        task_bucket,
        task_committed,
        claude_msgs,
        codex_totals,
        pending_secs,
        buckets,
    })
}
