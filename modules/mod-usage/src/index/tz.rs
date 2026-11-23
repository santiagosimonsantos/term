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
    posix: Option<PosixTz>,
    signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PosixTz {
    std_offset: i32,
    dst: Option<PosixDst>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PosixDst {
    dst_offset: i32,
    start: DstRule,
    end: DstRule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DstDate {
    MonthWeekDay { month: u8, week: u8, weekday: u8 },
    JulianNoLeap(u16),
    ZeroBasedDay(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DstRule {
    date: DstDate,
    time_secs: i32,
}

impl PosixTz {
    fn offset_secs(&self, unix_secs: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std_offset;
        };
        let local_std = unix_secs.saturating_add(i64::from(self.std_offset));
        let (year, _, _) = civil_from_days(local_std.div_euclid(86_400));
        let start_utc = rule_to_utc(year, dst.start, self.std_offset);
        let end_utc = rule_to_utc(year, dst.end, dst.dst_offset);
        let in_dst = if start_utc <= end_utc {
            unix_secs >= start_utc && unix_secs < end_utc
        } else {
            unix_secs >= start_utc || unix_secs < end_utc
        };
        if in_dst {
            dst.dst_offset
        } else {
            self.std_offset
        }
    }
}

impl Tz {
    pub(crate) fn system() -> Self {
        if let Ok(tz) = std::env::var("TZ")
            && !tz.is_empty()
            && let Some(parsed) = Self::from_env(&tz)
        {
            return parsed;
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
            posix: None,
            signature: format!("fixed:{offset_secs}"),
        }
    }

    pub(crate) fn signature(&self) -> &str {
        &self.signature
    }

    pub(crate) fn offset_secs(&self, unix_secs: i64) -> i32 {
        if self.transitions.is_empty() {
            return self
                .posix
                .as_ref()
                .map_or(self.fallback, |p| p.offset_secs(unix_secs));
        }
        if let Some(&last) = self.transitions.last()
            && unix_secs >= last
            && let Some(posix) = &self.posix
        {
            return posix.offset_secs(unix_secs);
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
        let posix = parse_posix_tz(spec)?;
        let fallback = posix.std_offset;
        Some(Self {
            transitions: Vec::new(),
            indices: Vec::new(),
            offsets: vec![fallback],
            fallback,
            posix: Some(posix),
            signature: format!("posix:{spec}"),
        })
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
    let year = i64::from(parse_digits(&b[0..4])?);
    let month = parse_digits(&b[5..7])?;
    let day = parse_digits(&b[8..10])?;
    let hour = i64::from(parse_digits(&b[11..13])?);
    let min = i64::from(parse_digits(&b[14..16])?);
    let sec = i64::from(parse_digits(&b[17..19])?);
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
    let tz_offset: i64 = if i == b.len() || (matches!(b[i], b'Z' | b'z') && i + 1 == b.len()) {
        0
    } else if matches!(b[i], b'+' | b'-') {
        let sign: i64 = if b[i] == b'+' { 1 } else { -1 };
        let rest = &b[i + 1..];
        let (oh, om) = if rest.len() == 5 && rest[2] == b':' {
            (
                i64::from(parse_digits(&rest[0..2])?),
                i64::from(parse_digits(&rest[3..5])?),
            )
        } else if rest.len() == 4 {
            (
                i64::from(parse_digits(&rest[0..2])?),
                i64::from(parse_digits(&rest[2..4])?),
            )
        } else if rest.len() == 2 {
            (i64::from(parse_digits(&rest[0..2])?), 0)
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

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + i64::from(m <= 2), m, d)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u8) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn rule_to_utc(year: i64, rule: DstRule, active_offset: i32) -> i64 {
    let day_index = match rule.date {
        DstDate::MonthWeekDay {
            month,
            week,
            weekday,
        } => {
            let first_day = days_from_civil(year, u32::from(month), 1).unwrap_or(0);
            let first_dow = (first_day + 4).rem_euclid(7) as u8;
            let delta = (7 + weekday - first_dow) % 7;
            let mut dom = 1 + u32::from(delta) + u32::from(week.saturating_sub(1)) * 7;
            let dim = days_in_month(year, month);
            if dom > dim {
                dom -= 7;
            }
            first_day + i64::from(dom - 1)
        }
        DstDate::JulianNoLeap(j) => {
            let jan1 = days_from_civil(year, 1, 1).unwrap_or(0);
            let mut offset = i64::from(j.saturating_sub(1));
            if is_leap_year(year) && j >= 60 {
                offset += 1;
            }
            jan1 + offset
        }
        DstDate::ZeroBasedDay(n) => {
            let jan1 = days_from_civil(year, 1, 1).unwrap_or(0);
            jan1 + i64::from(n)
        }
    };
    day_index * 86_400 + i64::from(rule.time_secs) - i64::from(active_offset)
}

fn parse_posix_tz(spec: &str) -> Option<PosixTz> {
    let mut rest = spec.trim();
    if rest.is_empty() {
        return None;
    }
    rest = skip_tz_name(rest)?;
    let (std_posix, after_std) = parse_signed_hms(rest, false)?;
    let std_offset = -std_posix;
    if after_std.is_empty() {
        return Some(PosixTz {
            std_offset,
            dst: None,
        });
    }
    let after_dst_name = skip_tz_name(after_std)?;
    let (dst_offset, after_dst_off) = if after_dst_name.starts_with(',') {
        (std_offset + 3600, after_dst_name)
    } else {
        let (dst_posix, tail) = parse_signed_hms(after_dst_name, false)?;
        (-dst_posix, tail)
    };
    let rules_str = after_dst_off.strip_prefix(',')?;
    let (start_str, end_str) = rules_str.split_once(',')?;
    let start = parse_dst_rule(start_str)?;
    let end = parse_dst_rule(end_str)?;
    Some(PosixTz {
        std_offset,
        dst: Some(PosixDst {
            dst_offset,
            start,
            end,
        }),
    })
}

fn skip_tz_name(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('<') {
        let end = rest.find('>')?;
        if end == 0 {
            return None;
        }
        Some(&rest[end + 1..])
    } else {
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        (i > 0).then_some(&s[i..])
    }
}

fn parse_signed_hms(s: &str, allow_wide_hours: bool) -> Option<(i32, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let sign = if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
        -1
    } else if i < bytes.len() && bytes[i] == b'+' {
        i += 1;
        1
    } else {
        1
    };
    let (h, next) = read_u32_prefix(&s[i..])?;
    let max_h = if allow_wide_hours { 167 } else { 24 };
    if h > max_h {
        return None;
    }
    let mut rest = next;
    let mut m = 0u32;
    let mut sec = 0u32;
    if let Some(after_colon) = rest.strip_prefix(':') {
        let (min_val, next) = read_u32_prefix(after_colon)?;
        if min_val > 59 {
            return None;
        }
        m = min_val;
        rest = next;
        if let Some(after_colon2) = rest.strip_prefix(':') {
            let (sec_val, next) = read_u32_prefix(after_colon2)?;
            if sec_val > 59 {
                return None;
            }
            sec = sec_val;
            rest = next;
        }
    }
    let total = (h as i32) * 3600 + (m as i32) * 60 + (sec as i32);
    Some((sign * total, rest))
}

fn read_u32_prefix(s: &str) -> Option<(u32, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut n = 0u32;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        n = n.checked_mul(10)?.checked_add(u32::from(bytes[i] - b'0'))?;
        i += 1;
    }
    (i > 0).then_some((n, &s[i..]))
}

fn parse_dst_rule(s: &str) -> Option<DstRule> {
    let (date_str, time_str) = match s.split_once('/') {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let date = if let Some(rest) = date_str.strip_prefix('M') {
        let mut parts = rest.split('.');
        let month: u8 = parts.next()?.parse().ok()?;
        let week: u8 = parts.next()?.parse().ok()?;
        let weekday: u8 = parts.next()?.parse().ok()?;
        if parts.next().is_some()
            || !(1..=12).contains(&month)
            || !(1..=5).contains(&week)
            || weekday > 6
        {
            return None;
        }
        DstDate::MonthWeekDay {
            month,
            week,
            weekday,
        }
    } else if let Some(rest) = date_str.strip_prefix('J') {
        let j: u16 = rest.parse().ok()?;
        if !(1..=365).contains(&j) {
            return None;
        }
        DstDate::JulianNoLeap(j)
    } else {
        let n: u16 = date_str.parse().ok()?;
        if n > 365 {
            return None;
        }
        DstDate::ZeroBasedDay(n)
    };
    let time_secs = match time_str {
        Some(t) => {
            let (secs, tail) = parse_signed_hms(t, true)?;
            if !tail.is_empty() {
                return None;
            }
            secs
        }
        None => 7200,
    };
    Some(DstRule { date, time_secs })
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

pub(crate) fn parse_tzif(data: &[u8]) -> Option<Tz> {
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
    let isutcnt = read_be_u32(data, header_off + 20)?;
    let isstdcnt = read_be_u32(data, header_off + 24)?;
    let leapcnt = read_be_u32(data, header_off + 28)?;
    let timecnt = read_be_u32(data, header_off + 32)?;
    let typecnt = read_be_u32(data, header_off + 36)?;
    let charcnt = read_be_u32(data, header_off + 40)?;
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
    let leap_entry = if wide { 12usize } else { 8usize };
    let tail_skip = charcnt
        .checked_add(leapcnt.checked_mul(leap_entry)?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;
    pos = pos.checked_add(tail_skip)?;
    let posix = if wide
        && let Some(after) = data.get(pos..)
        && let Some(rest) = after.strip_prefix(b"\n")
        && let Some(end) = rest.iter().position(|&b| b == b'\n')
        && let Ok(footer) = std::str::from_utf8(&rest[..end])
        && !footer.is_empty()
    {
        parse_posix_tz(footer)
    } else {
        None
    };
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
        posix,
        signature: format!("tzif:{}:{hash:016x}", data.len()),
    })
}
