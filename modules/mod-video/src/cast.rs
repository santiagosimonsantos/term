use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CastEventKind {
    Output(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastEvent {
    pub time: Duration,
    pub kind: CastEventKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastRecording {
    pub version: u8,
    pub cols: u16,
    pub rows: u16,
    pub title: Option<String>,
    pub events: Vec<CastEvent>,
    pub duration: Duration,
}

impl CastRecording {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let content =
            fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&content)
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let mut lines = input.lines().enumerate().filter_map(|(idx, raw)| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some((idx + 1, trimmed))
            }
        });

        let (header_line, header_str) = lines
            .next()
            .ok_or_else(|| "empty cast recording".to_owned())?;
        let header: Value = serde_json::from_str(header_str)
            .map_err(|e| format!("invalid cast header at line {header_line}: {e}"))?;
        let header_obj = header
            .as_object()
            .ok_or_else(|| "cast header must be a JSON object".to_owned())?;

        let version_raw = header_obj
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| "cast header missing version".to_owned())?;
        let version = match version_raw {
            2 => 2u8,
            3 => 3u8,
            other => return Err(format!("unsupported cast version: {other}")),
        };

        let (cols, rows) = parse_header_dims(header_obj)?;
        let title = header_obj
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut events = Vec::new();
        let mut elapsed_secs = 0.0f64;

        for (line_no, line) in lines {
            if version == 3 && line.starts_with('#') {
                continue;
            }
            let val: Value = serde_json::from_str(line)
                .map_err(|e| format!("invalid cast event at line {line_no}: {e}"))?;
            let arr = val
                .as_array()
                .filter(|a| a.len() >= 3)
                .ok_or_else(|| format!("cast event at line {line_no} must be a 3-item array"))?;
            let raw_t = arr[0]
                .as_f64()
                .filter(|t| t.is_finite() && *t >= 0.0)
                .ok_or_else(|| format!("invalid timestamp at line {line_no}"))?;
            let code = arr[1]
                .as_str()
                .ok_or_else(|| format!("invalid event code at line {line_no}"))?;
            let data = arr[2]
                .as_str()
                .ok_or_else(|| format!("invalid event data at line {line_no}"))?;

            let abs_secs = if version == 3 {
                elapsed_secs += raw_t;
                elapsed_secs
            } else {
                elapsed_secs = elapsed_secs.max(raw_t);
                elapsed_secs
            };

            let kind = match code {
                "o" => CastEventKind::Output(data.as_bytes().to_vec()),
                "r" => {
                    let (c, r) = parse_resize(data)
                        .ok_or_else(|| format!("invalid resize {data:?} at line {line_no}"))?;
                    CastEventKind::Resize { cols: c, rows: r }
                }
                _ => continue,
            };

            events.push(CastEvent {
                time: Duration::from_secs_f64(abs_secs),
                kind,
            });
        }

        let duration = events.last().map_or(Duration::ZERO, |e| e.time);
        Ok(Self {
            version,
            cols,
            rows,
            title,
            events,
            duration,
        })
    }
}

fn parse_header_dims(obj: &serde_json::Map<String, Value>) -> Result<(u16, u16), String> {
    let term_obj = obj.get("term").and_then(Value::as_object);
    let cols = read_dim(obj.get("width"))
        .or_else(|| term_obj.and_then(|t| read_dim(t.get("cols"))))
        .ok_or_else(|| "cast header missing valid width/cols".to_owned())?;
    let rows = read_dim(obj.get("height"))
        .or_else(|| term_obj.and_then(|t| read_dim(t.get("rows"))))
        .ok_or_else(|| "cast header missing valid height/rows".to_owned())?;
    Ok((cols, rows))
}

fn read_dim(val: Option<&Value>) -> Option<u16> {
    let n = val?.as_u64()?;
    if n == 0 {
        return None;
    }
    u16::try_from(n).ok()
}

fn parse_resize(data: &str) -> Option<(u16, u16)> {
    let (c, r) = data.split_once('x').or_else(|| data.split_once('X'))?;
    let cols: u16 = c.trim().parse().ok()?;
    let rows: u16 = r.trim().parse().ok()?;
    (cols > 0 && rows > 0).then_some((cols, rows))
}
