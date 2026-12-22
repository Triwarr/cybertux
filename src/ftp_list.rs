//! Understanding what FTP servers write about the files in a folder.
//!
//! There is no standard for LIST, so a line is only accepted when all of it makes sense. A
//! line that doesn't is reported as such: guessing would show files that don't exist, or
//! hide files that do.

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: Vec<u8>,
    pub kind: Kind,
    pub size: Option<u64>,
    /// As on the server's clock; for MLSD that's UTC.
    pub time: Option<i64>,
    /// How exact the time is, in seconds.
    pub prec: u32,
    pub mode: Option<u32>,
    /// Where a link points to.
    pub link_to: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Item(Item),
    /// Nothing about a file: "total 12", the folder itself, its parent.
    Other,
    Unknown,
}

/// One line of LIST. `now`: the current time, for dates without a year.
pub fn parse_list(raw: &[u8], now: i64) -> Line {
    let raw = trim_end(raw);
    if raw.is_empty() {
        return Line::Other;
    }
    let t = tokens(raw);
    if t.len() == 2 && word(raw, t[0]).eq_ignore_ascii_case("total") && digits(word(raw, t[1])) {
        return Line::Other;
    }
    let item = parse_unix(raw, &t, now).or_else(|| parse_dos(raw, &t));
    match item {
        Some(i) if i.name == b"." || i.name == b".." => Line::Other,
        Some(i) if !i.name.is_empty() && !i.name.contains(&b'/') => Line::Item(i),
        _ => Line::Unknown,
    }
}

/// One line of MLSD (or MLST): "type=file;size=12;modify=20261222143000; name"
pub fn parse_mlsd(raw: &[u8]) -> Line {
    // Everything after the first space is the name, also when it contains ";" or spaces.
    let Some(sp) = raw.iter().position(|b| *b == b' ') else { return Line::Unknown };
    let (facts, name) = (String::from_utf8_lossy(&raw[..sp]).into_owned(), raw[sp + 1..].to_vec());
    let mut i = Item { name, kind: Kind::File, size: None, time: None, prec: 1, mode: None, link_to: None };
    let mut typed = false;
    for f in facts.split(';') {
        let Some((k, v)) = f.split_once('=') else { continue };
        match k.to_ascii_lowercase().as_str() {
            "type" => {
                typed = true;
                let v = v.to_ascii_lowercase();
                match v.as_str() {
                    "cdir" | "pdir" => return Line::Other,
                    "dir" => i.kind = Kind::Dir,
                    _ if v.starts_with("os.unix=slink") || v.starts_with("os.unix=symlink") => i.kind = Kind::Link,
                    _ => {}
                }
            }
            "size" => i.size = v.parse().ok(),
            "modify" => i.time = parse_stamp(v),
            // (Servers made with pyftpdlib write "0o644".)
            "unix.mode" => i.mode = u32::from_str_radix(v.trim_start_matches("0o"), 8).ok().map(|m| m & 0o7777),
            _ => {}
        }
    }
    if !typed || i.name.is_empty() {
        return Line::Unknown;
    }
    if i.name == b"." || i.name == b".." {
        return Line::Other;
    }
    if i.kind == Kind::Dir {
        i.size = None;
    }
    Line::Item(i)
}

/// "20261222143000" or "20261222143000.123"
pub fn parse_stamp(s: &str) -> Option<i64> {
    let s = s.trim();
    let s = s.split('.').next()?;
    if s.len() != 14 || !digits(s) {
        return None;
    }
    NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M%S").ok().map(|d| d.and_utc().timestamp())
}

type Span = (usize, usize);

fn tokens(raw: &[u8]) -> Vec<Span> {
    let mut v = Vec::new();
    let mut start = None;
    for (i, b) in raw.iter().enumerate() {
        match (b == &b' ' || b == &b'\t', start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                v.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        v.push((s, raw.len()));
    }
    v
}

fn word(raw: &[u8], t: Span) -> &str {
    std::str::from_utf8(&raw[t.0..t.1]).unwrap_or("?")
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn trim_end(raw: &[u8]) -> &[u8] {
    // A name may end in a space, but not the line in a line end.
    let mut r = raw;
    while let [rest @ .., b'\n'] = r {
        r = rest;
    }
    if r.iter().all(|b| b.is_ascii_whitespace()) { &[] } else { r }
}

/// "-rw-r--r--   1 user  group   1234 Dec 22 14:30 name", as `ls -l` writes it. The owner and
/// group can be missing, or contain spaces.
fn parse_unix(raw: &[u8], t: &[Span], now: i64) -> Option<Item> {
    let perm = word(raw, *t.first()?).as_bytes();
    if !(10..=11).contains(&perm.len()) || !b"-dlbcpsDC".contains(&perm[0]) || !perm[1..10].iter().all(|b| b"rwxsStTlL-".contains(b)) {
        return None;
    }
    if perm.len() == 11 && !b"+.@".contains(&perm[10]) {
        return None;
    }
    // The date is what gives the line its structure: right before it is the size, and right
    // after it, behind one space, the name.
    for i in 2..t.len() {
        let size = word(raw, t[i - 1]);
        if !digits(size) {
            continue;
        }
        let Some((time, prec, last)) = parse_date(raw, &t[i..], now) else { continue };
        let end = t[i + last].1;
        let rest = raw.get(end + 1..)?;
        let kind = match perm[0] {
            b'd' => Kind::Dir,
            b'l' => Kind::Link,
            _ => Kind::File,
        };
        let mut name = rest.to_vec();
        let mut link_to = None;
        if kind == Kind::Link {
            if let Some(p) = find(rest, b" -> ") {
                name.truncate(p);
                link_to = Some(rest[p + 4..].to_vec());
            }
        }
        if kind == Kind::Dir {
            while name.len() > 1 && name.ends_with(b"/") {
                name.pop();
            }
        }
        let special = b"bcps".contains(&perm[0]);
        return Some(Item {
            name,
            kind,
            size: if kind == Kind::Dir || special { None } else { size.parse().ok() },
            time: Some(time),
            prec,
            mode: Some(mode_bits(&perm[1..10])),
            link_to,
        });
    }
    None
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn mode_bits(p: &[u8]) -> u32 {
    let mut m = 0;
    for (i, b) in p.iter().enumerate() {
        let bit = 0o400 >> i;
        match b {
            b'r' | b'w' | b'x' => m |= bit,
            b's' | b't' => m |= bit,
            _ => {}
        }
        if matches!(b, b's' | b'S' | b't' | b'T') {
            m |= [0o4000, 0o2000, 0o1000][i / 3];
        }
    }
    m
}

fn month(s: &str) -> Option<u32> {
    let s = s.trim_end_matches('.');
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| s.eq_ignore_ascii_case(m)).map(|i| i as u32 + 1)
}

fn day(s: &str) -> Option<u32> {
    let s = s.trim_end_matches('.');
    if digits(s) && s.len() <= 2 { s.parse().ok().filter(|d| (1..=31).contains(d)) } else { None }
}

fn clock(s: &str) -> Option<NaiveTime> {
    let (h, rest) = s.split_once(':')?;
    let (m, sec) = match rest.split_once(':') {
        Some((m, s)) => (m, s.split('.').next()?),
        None => (rest, "0"),
    };
    if !digits(h) || !digits(m) || !digits(sec) {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, sec.parse().ok()?)
}

/// A date at the start of these words: the time, how exact it is, and its last word.
fn parse_date(raw: &[u8], t: &[Span], now: i64) -> Option<(i64, u32, usize)> {
    let w = |i: usize| t.get(i).map(|t| word(raw, *t)).unwrap_or("");
    // 2026-12-22 14:30[:05[.123] [+0100]]
    if let (Ok(d), Some(c)) = (NaiveDate::parse_from_str(w(0), "%Y-%m-%d"), clock(w(1))) {
        let zone = w(2);
        let has_zone = zone.len() == 5 && (zone.starts_with('+') || zone.starts_with('-')) && digits(&zone[1..]);
        let prec = if w(1).matches(':').count() == 2 { 1 } else { 60 };
        return Some((d.and_time(c).and_utc().timestamp(), prec, if has_zone { 2 } else { 1 }));
    }
    // Dec 22 14:30, Dec 22 2025, 22 Dec 14:30
    let (m, d) = match (month(w(0)), day(w(1))) {
        (Some(m), Some(d)) => (m, d),
        _ => (month(w(1))?, day(w(0))?),
    };
    let y = w(2);
    if digits(y) && y.len() == 4 {
        let d = NaiveDate::from_ymd_opt(y.parse().ok()?, m, d)?;
        return Some((d.and_time(NaiveTime::MIN).and_utc().timestamp(), 86_400, 2));
    }
    let c = clock(y)?;
    // Without a year it's the most recent one (the server's clock can be a day ahead of ours).
    let this = chrono::DateTime::from_timestamp(now, 0)?.year();
    let time = (0..9).filter_map(|k| NaiveDate::from_ymd_opt(this + 1 - k, m, d)).map(|d| d.and_time(c).and_utc().timestamp()).find(|t| *t <= now + 86_400)?;
    Some((time, 60, 2))
}

/// "12-22-26  02:30PM       <DIR>          name", as Windows servers write it.
fn parse_dos(raw: &[u8], t: &[Span]) -> Option<Item> {
    let [d, c, s, ..] = t[..] else { return None };
    let date = word(raw, d);
    let sep = date.chars().find(|c| !c.is_ascii_digit())?;
    let n: Vec<u32> = date.split(sep).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [a, b, y] = n[..] else { return None };
    let (y, m, dd) = match (sep, date.find(sep)) {
        ('-' | '/', Some(4)) => (a, b, y),
        ('-' | '/', _) => (if y < 70 { 2000 + y } else if y < 100 { 1900 + y } else { y }, a, b),
        _ => return None,
    };
    let date = NaiveDate::from_ymd_opt(y as i32, m, dd)?;
    let c = word(raw, c).to_ascii_uppercase();
    let (hm, half) = match (c.strip_suffix("AM").or(c.strip_suffix('A')), c.strip_suffix("PM").or(c.strip_suffix('P'))) {
        (Some(x), _) => (x, Some(0)),
        (_, Some(x)) => (x, Some(12)),
        _ => (c.as_str(), None),
    };
    let mut time = clock(hm)?;
    if let Some(add) = half {
        use chrono::Timelike;
        time = time.with_hour(time.hour() % 12 + add)?;
    }
    let what = word(raw, s);
    let dir = what.eq_ignore_ascii_case("<DIR>") || what.eq_ignore_ascii_case("<JUNCTION>") || what.eq_ignore_ascii_case("<SYMLINKD>");
    if !dir && !digits(what) {
        return None;
    }
    let rest = raw.get(s.1 + 1..)?;
    let name = if dir { &rest[rest.iter().position(|b| *b != b' ')?..] } else { rest };
    Some(Item {
        name: name.to_vec(),
        kind: if dir { Kind::Dir } else { Kind::File },
        size: if dir { None } else { what.parse().ok() },
        time: Some(date.and_time(time).and_utc().timestamp()),
        prec: 60,
        mode: None,
        link_to: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap().and_utc().timestamp()
    }

    fn list(line: &str) -> (String, Kind, Option<u64>, Option<i64>, u32, Option<u32>) {
        match parse_list(line.as_bytes(), at("2026-12-22 15:00")) {
            Line::Item(i) => (String::from_utf8(i.name).unwrap(), i.kind, i.size, i.time, i.prec, i.mode),
            o => panic!("{line}: {o:?}"),
        }
    }

    #[test]
    fn unix_listings() {
        assert_eq!(list("-rw-r--r--    1 1000     1000         4211 Dec 21 22:44 notes.txt"), ("notes.txt".into(), Kind::File, Some(4211), Some(at("2026-12-21 22:44")), 60, Some(0o644)));
        assert_eq!(list("drwxr-sr-t   2 www  www-data 4096 Feb  3  2025 my  folder "), ("my  folder ".into(), Kind::Dir, None, Some(at("2025-02-03 00:00")), 86_400, Some(0o3755)));
        // Groups with a space, ACL and SELinux marks, no group at all, names like dates.
        assert_eq!(list("-rw-rw-r--+  1 COMPANY\\alice domain users 12 Dec  1 09:05 a.txt").0, "a.txt");
        assert_eq!(list("-rw-r--r--.  1 root root 12 Dec  1 09:05 b.txt").0, "b.txt");
        assert_eq!(list("-rw-r--r--   1 ftp 12 Dec  1 09:05 c.txt").2, Some(12));
        assert_eq!(list("-rw-r--r--   1 a b 5 Dec  1 09:05 12 Dec 1 2024 report").0, "12 Dec 1 2024 report");
        assert_eq!(list("-rw-r--r--   1 a b 5 Dec  1 09:05  leading").0, " leading");
        // A date in the "future" is last year's.
        assert_eq!(list("-rw-r--r--   1 a b 5 Dec 31 09:05 x").3, Some(at("2025-12-31 09:05")));
        assert_eq!(list("-rw-r--r--   1 a b 5 Feb 29 09:05 x").3, Some(at("2024-02-29 09:05")));
        assert_eq!(list("lrwxrwxrwx   1 a b 5 Dec  1 09:05 link -> ../some where").0, "link");
        assert_eq!(list("-rw-r--r-- 1 a b 5 2026-12-01 09:05:07.123 +0100 iso").0, "iso");
        assert_eq!(list("crw-rw-rw- 1 root root 1, 3 Dec  1 09:05 null").2, None);
        assert_eq!(list("-rw-r--r-- 1 a b 5 22 Dec 09:05 dutch").0, "dutch");
    }

    #[test]
    fn windows_listings() {
        assert_eq!(list("12-22-26  02:49PM       <DIR>          aspnet client"), ("aspnet client".into(), Kind::Dir, None, Some(at("2026-12-22 14:49")), 60, None));
        assert_eq!(list("12-22-2026  12:05AM                 1234 a b.txt"), ("a b.txt".into(), Kind::File, Some(1234), Some(at("2026-12-22 00:05")), 60, None));
        assert_eq!(list("2026-12-22  14:05                  7 iso.txt").3, Some(at("2026-12-22 14:05")));
    }

    #[test]
    fn other_lines() {
        let p = |s: &str| parse_list(s.as_bytes(), at("2026-12-22 15:00"));
        for s in ["total 8", "", "   ", "drwxr-xr-x 2 a b 4096 Dec  1 09:05 .", "drwxr-xr-x 2 a b 4096 Dec  1 09:05 .."] {
            assert_eq!(p(s), Line::Other, "{s}");
        }
        for s in ["ls: cannot open directory: Permission denied", "notes.txt", "-rw-r--r-- something else", "drwxr-xr-x 2 a b 4096 Dec  1 09:05 a/../b"] {
            assert_eq!(p(s), Line::Unknown, "{s}");
        }
    }

    #[test]
    fn mlsd() {
        let p = |s: &str| match parse_mlsd(s.as_bytes()) {
            Line::Item(i) => (String::from_utf8(i.name).unwrap(), i.kind, i.size, i.time, i.mode),
            o => panic!("{s}: {o:?}"),
        };
        assert_eq!(p("modify=20261222143000;perm=adfr;size=12;type=file;UNIX.mode=0640; z;b.txt"), ("z;b.txt".into(), Kind::File, Some(12), Some(at("2026-12-22 14:30")), Some(0o640)));
        assert_eq!(p("Type=dir;Modify=20261222143000.5;  two spaces"), (" two spaces".into(), Kind::Dir, None, Some(at("2026-12-22 14:30")), None));
        assert_eq!(p("type=OS.unix=slink:/x;size=3; l").1, Kind::Link);
        assert_eq!(p("type=file;unix.mode=0o600; x").4, Some(0o600));
        assert_eq!(parse_mlsd(b"type=cdir;modify=20261222143000; /x"), Line::Other);
        assert_eq!(parse_mlsd(b"nonsense"), Line::Unknown);
        assert_eq!(parse_mlsd(b"-rw-r--r-- 1 a b 5 Dec  1 09:05 x"), Line::Unknown);
    }
}
