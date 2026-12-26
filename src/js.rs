//! JavaScript string, date and Windows path rules that the logs and the page rely on.

use std::{sync::LazyLock, time::SystemTime};

use regex::Regex;
use serde_json::Value;

/// What `\s` and `trim()` match in JavaScript.
pub fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// The first `n` UTF-16 units. Half of a pair at the cut becomes U+FFFD.
pub fn cut(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.into();
    }
    let mut left = n;
    let mut out = String::new();
    for c in s.chars() {
        if c.len_utf16() > left {
            if left == 1 {
                out.push('\u{fffd}');
            }
            break;
        }
        left -= c.len_utf16();
        out.push(c);
    }
    out
}

/// Replaces the tags that Claude Code puts around pasted text.
pub fn without_paste_tags(s: &str, with: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new("</?pasted_content[^>]*>").unwrap());
    TAG.replace_all(s, with).into_owned()
}

pub fn one_line(s: &str) -> String {
    let s = without_paste_tags(s, " ");
    s.split(is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `String(v ?? fallback)` for the values found in the logs.
pub fn string(v: &Value, fallback: &str) -> String {
    match v {
        Value::Null => fallback.into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Milliseconds since 1970, with a fraction, as `mtimeMs` gives them.
pub fn ms(t: SystemTime) -> f64 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as f64 / 1e6,
        Err(e) => -(e.duration().as_nanos() as f64 / 1e6),
    }
}

pub fn now() -> f64 {
    ms(SystemTime::now()).floor()
}

/// `new Date(ms).toISOString()`. Day arithmetic: Howard Hinnant, "chrono-compatible low-level date algorithms".
pub fn iso(ms: f64) -> String {
    let ms = ms as i64;
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// `Date.parse` for "2026-01-02T03:04:05[.678]Z", the only form in the logs. NaN otherwise.
pub fn parse_iso(s: &str) -> f64 {
    let parse = || -> Option<f64> {
        let (date, time) = s.strip_suffix('Z')?.split_once('T')?;
        let mut date = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
        let (year, month, day) = (date.next()??, date.next()??, date.next()??);
        let mut time = time.splitn(3, ':');
        let hour: i64 = time.next()?.parse().ok()?;
        let minute: i64 = time.next()?.parse().ok()?;
        let second: f64 = time.next()?.parse().ok()?;
        let valid = (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && (0..24).contains(&hour)
            && (0..60).contains(&minute)
            && (0.0..60.0).contains(&second);
        if !valid {
            return None;
        }
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
        let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
        Some(((days * 24 + hour) * 60 + minute) as f64 * 60_000.0 + (second * 1000.0).round())
    };
    parse().unwrap_or(f64::NAN)
}

const WINDOWS: bool = cfg!(windows);

fn is_sep(c: char) -> bool {
    c == '/' || (WINDOWS && c == '\\')
}

fn drive(p: &str) -> Option<&str> {
    let b = p.as_bytes();
    (WINDOWS && b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| &p[..2])
}

/// `path.normalize`.
pub fn normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let sep = if WINDOWS { "\\" } else { "/" };
    let mut root = String::new();
    let mut rest = p;
    let mut absolute = p.starts_with(is_sep);
    if let Some(d) = drive(p) {
        root = d.into();
        rest = &p[2..];
        absolute = rest.starts_with(is_sep);
    } else if WINDOWS && absolute && p[1..].starts_with(is_sep) {
        // \\server\share
        let mut parts = p[2..].splitn(3, is_sep);
        if let (Some(server), Some(share)) = (parts.next(), parts.next())
            && !server.is_empty()
            && !share.is_empty()
        {
            root = format!("\\\\{server}\\{share}");
            rest = parts.next().unwrap_or("");
        }
    }
    let mut kept: Vec<&str> = Vec::new();
    for part in rest.split(is_sep) {
        match part {
            "" | "." => {}
            ".." if kept.last().is_some_and(|last| *last != "..") => {
                kept.pop();
            }
            ".." if absolute => {}
            _ => kept.push(part),
        }
    }
    let mut tail = kept.join(sep);
    if tail.is_empty() && !absolute {
        tail = ".".into();
    }
    if !kept.is_empty() && rest.ends_with(is_sep) {
        tail += sep;
    }
    format!("{root}{}{tail}", if absolute { sep } else { "" })
}

/// `path.basename`.
pub fn basename(p: &str) -> &str {
    let p = if drive(p).is_some() { &p[2..] } else { p };
    let p = p.trim_end_matches(is_sep);
    p.rsplit(is_sep).next().unwrap_or(p)
}

/// `path.extname`, in lower case.
pub fn extension(p: &str) -> String {
    let name = basename(p);
    match name.rfind('.') {
        Some(at) if at > 0 && name != ".." => name[at..].to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for s in [
            "1970-01-01T00:00:00.000Z",
            "2024-02-29T23:59:59.999Z",
            "2026-12-25T10:20:30.045Z",
            "2000-03-01T00:00:00.001Z",
        ] {
            assert_eq!(iso(parse_iso(s)), s);
        }
        assert_eq!(parse_iso("2026-01-02T00:00:00.000Z"), 1_767_312_000_000.0);
        assert!(parse_iso("yesterday").is_nan());
    }

    #[test]
    fn cuts_by_utf16_units() {
        assert_eq!(cut("abc", 2), "ab");
        assert_eq!(cut("é漢x", 2), "é漢");
        assert_eq!(cut("a😀b", 3), "a😀");
        assert_eq!(cut("a😀b", 2), "a\u{fffd}");
    }

    #[cfg(windows)]
    #[test]
    fn follows_the_path_rules_of_node() {
        // Expected values printed by Node's path.win32.
        for (from, to) in [
            ("C:/a//b/../c.txt", r"C:\a\c.txt"),
            (r"C:\a\", r"C:\a\"),
            (r"C:\..\a", r"C:\a"),
            ("C:/", r"C:\"),
            ("relative.html", "relative.html"),
            ("../x/./y", r"..\x\y"),
            ("a/..", "."),
            (r"\\server\share\x\..\y.html", r"\\server\share\y.html"),
            ("/tmp/x", r"\tmp\x"),
        ] {
            assert_eq!(normalize(from), to, "{from}");
        }
        assert_eq!(basename(r"C:\a\b\"), "b");
        assert_eq!(basename(r"C:\"), "");
        assert_eq!(extension(r"C:\a.b\X.PNG"), ".png");
        assert_eq!(extension(r"C:\a.b\.html"), "");
        assert_eq!(extension(r"C:\a.b\c"), "");
    }
}
