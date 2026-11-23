use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tz {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    offsets: Vec<i32>,
    fallback: i32,
    signature: String,
}

impl Tz {
    pub(crate) fn system() -> Self {
        if let Ok(tz) = std::env::var("TZ")
            && !tz.is_empty()
        {
            if let Some(parsed) = Self::from_env(&tz) {
                return parsed;
            }
        }
        if let Some(parsed) = Self::from_file(Path::new("/etc/localtime")) {
            return parsed;
        }
        Self::fixed(0)
    }

    pub(crate) fn fixed(offset_secs: i32) -> Self {
        Self {
            transitions: Vec::new(),
            indices: Vec::new(),
            offsets: vec![offset_secs],
            fallback: offset_secs,
            signature: format!("fixed:{offset_secs}"),
        }
    }

    pub(crate) fn signature(&self) -> &str {
        &self.signature
    }

    pub(crate) fn offset_secs(&self, unix_secs: i64) -> i32 {
        if self.transitions.is_empty() {
            return self.fallback;
        }
        let pos = self.transitions.partition_point(|&t| t <= unix_secs);
        if pos == 0 {
            return self.fallback;
        }
        let idx = usize::from(self.indices[pos - 1]);
        self.offsets.get(idx).copied().unwrap_or(self.fallback)
    }

    pub(crate) fn local_bucket(&self, unix_secs: i64) -> (i32, u8, u8) {
        let local = unix_secs.saturating_add(i64::from(self.offset_secs(unix_secs)));
        let day = local.div_euclid(86_400) as i32;
        let rem = local.rem_euclid(86_400);
        let hour = (rem / 3600) as u8;
        let weekday = (day + 3).rem_euclid(7) as u8;
        (day, hour, weekday)
    }

    pub(crate) fn local_day(&self, unix_secs: i64) -> i32 {
        self.local_bucket(unix_secs).0
    }

    fn from_env(raw: &str) -> Option<Self> {
        let spec = raw.strip_prefix(':').unwrap_or(raw).trim();
        if spec.is_empty() {
            return None;
        }
        if matches!(spec, "UTC" | "GMT" | "UTC0" | "GMT0" | "Z") {
            return Some(Self::fixed(0));
        }
        if spec.starts_with('/') {
            return Self::from_file(Path::new(spec));
        }
        let zoneinfo = Path::new("/usr/share/zoneinfo").join(spec);
        if zoneinfo.is_file() {
            return Self::from_file(&zoneinfo);
        }
        parse_posix_fixed_offset(spec).map(Self::fixed)
    }

    fn from_file(path: &Path) -> Option<Self> {
        let data = fs::read(path).ok()?;
        parse_tzif(&data)
    }
}

pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn system_time_unix_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(err) => -(err.duration().as_secs() as i64),
    }
}

pub(crate) fn parse_timestamp_secs(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(if n.abs() > 100_000_000_000 {
            n / 1000
        } else {
            n
        });
    }
    if let Some(f) = value.as_f64().filter(|f| f.is_finite()) {
        let n = f as i64;
        return Some(if n.abs() > 100_000_000_000 {
            n / 1000
        } else {
            n
        });
    }
    let s = value.as_str()?.trim();
    parse_iso8601(s)
}

pub(crate) fn parse_iso8601(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let year = parse_digits(&b[0..4])? as i64;
    let month = parse_digits(&b[5..7])? as u32;
    let day = parse_digits(&b[8..10])? as u32;
    let hour = parse_digits(&b[11..13])? as i64;
    let min = parse_digits(&b[14..16])? as i64;
    let sec = parse_digits(&b[17..19])? as i64;
    if hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    let tz_offset: i64 = if i == b.len() {
        0
    } else if matches!(b[i], b'Z' | b'z') && i + 1 == b.len() {
        0
    } else if matches!(b[i], b'+' | b'-') {
        let sign: i64 = if b[i] == b'+' { 1 } else { -1 };
        let rest = &b[i + 1..];
        let (oh, om) = if rest.len() == 5 && rest[2] == b':' {
            (
                parse_digits(&rest[0..2])? as i64,
                parse_digits(&rest[3..5])? as i64,
            )
        } else if rest.len() == 4 {
            (
                parse_digits(&rest[0..2])? as i64,
                parse_digits(&rest[2..4])? as i64,
            )
        } else if rest.len() == 2 {
            (parse_digits(&rest[0..2])? as i64, 0)
        } else {
            return None;
        };
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * 3600 + om * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day)?;
    let secs = days * 86_400 + hour * 3600 + min * 60 + sec.min(59);
    Some(secs - tz_offset)
}

fn parse_digits(bytes: &[u8]) -> Option<u32> {
    let mut n = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u32::from(b - b'0');
    }
    Some(n)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
}

fn parse_posix_fixed_offset(spec: &str) -> Option<i32> {
    let bytes = spec.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == 0 || i == bytes.len() {
        return None;
    }
    let sign = if bytes[i] == b'-' {
        i += 1;
        1
    } else if bytes[i] == b'+' {
        i += 1;
        -1
    } else {
        -1
    };
    let rest = &spec[i..];
    let (h_str, m_str) = rest.split_once(':').unwrap_or((rest, "0"));
    if h_str.is_empty()
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let h: i32 = h_str.parse().ok()?;
    let m: i32 = m_str.parse().ok()?;
    if h > 24 || m > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

fn read_be_u32(data: &[u8], off: usize) -> Option<usize> {
    let chunk: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    usize::try_from(u32::from_be_bytes(chunk)).ok()
}

fn read_be_i32(data: &[u8], off: usize) -> Option<i32> {
    let chunk: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(chunk))
}

fn read_be_i64(data: &[u8], off: usize) -> Option<i64> {
    let chunk: [u8; 8] = data.get(off..off + 8)?.try_into().ok()?;
    Some(i64::from_be_bytes(chunk))
}

fn parse_tzif(data: &[u8]) -> Option<Tz> {
    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let mut header_off = 0usize;
    let mut wide = false;
    if version == b'2' || version == b'3' {
        let isutcnt = read_be_u32(data, 20)?;
        let isstdcnt = read_be_u32(data, 24)?;
        let leapcnt = read_be_u32(data, 28)?;
        let timecnt = read_be_u32(data, 32)?;
        let typecnt = read_be_u32(data, 36)?;
        let charcnt = read_be_u32(data, 40)?;
        let v1_body = timecnt
            .checked_mul(5)?
            .checked_add(typecnt.checked_mul(6)?)?
            .checked_add(charcnt)?
            .checked_add(leapcnt.checked_mul(8)?)?
            .checked_add(isstdcnt)?
            .checked_add(isutcnt)?;
        header_off = 44usize.checked_add(v1_body)?;
        if data.get(header_off..header_off + 4)? != b"TZif" {
            return None;
        }
        wide = true;
    }
    let timecnt = read_be_u32(data, header_off + 32)?;
    let typecnt = read_be_u32(data, header_off + 36)?;
    if typecnt == 0 {
        return None;
    }
    let mut pos = header_off.checked_add(44)?;
    let mut transitions = Vec::with_capacity(timecnt);
    if wide {
        for _ in 0..timecnt {
            transitions.push(read_be_i64(data, pos)?);
            pos = pos.checked_add(8)?;
        }
    } else {
        for _ in 0..timecnt {
            transitions.push(i64::from(read_be_i32(data, pos)?));
            pos = pos.checked_add(4)?;
        }
    }
    let indices = data.get(pos..pos.checked_add(timecnt)?)?.to_vec();
    pos = pos.checked_add(timecnt)?;
    let mut offsets = Vec::with_capacity(typecnt);
    let mut first_std = None;
    for _ in 0..typecnt {
        let utoff = read_be_i32(data, pos)?;
        let isdst = *data.get(pos + 4)?;
        if isdst == 0 && first_std.is_none() {
            first_std = Some(utoff);
        }
        offsets.push(utoff);
        pos = pos.checked_add(6)?;
    }
    let fallback = first_std.or_else(|| offsets.first().copied()).unwrap_or(0);
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(Tz {
        transitions,
        indices,
        offsets,
        fallback,
        signature: format!("tzif:{}:{hash:016x}", data.len()),
    })
}
