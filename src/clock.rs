//! FTP servers show dates on their own clock, without saying which one that is. This works
//! out how to turn them into real ones.
//!
//! - LIST usually has local time;
//! - MDTM should be UTC, but is local time on some servers (vsftpd as Debian sets it up).

use chrono::{DateTime, Local, Offset, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    /// Seconds ahead of UTC, summer and winter.
    Fixed(i64),
    /// Like this computer, also with summer time.
    Here,
}

impl Zone {
    /// Seconds ahead of UTC at a moment (UTC).
    pub fn offset_at(self, t: i64) -> i64 {
        match self {
            Zone::Fixed(o) => o,
            Zone::Here => DateTime::from_timestamp(t, 0).map(|d| Local.offset_from_utc_datetime(&d.naive_utc()).fix().local_minus_utc() as i64).unwrap_or(0),
        }
    }

    /// The moment (UTC) at which the clock there showed this time.
    pub fn to_utc(self, shown: i64) -> i64 {
        // The offset can differ around the change to summer time: try again with the result.
        let t = shown - self.offset_at(shown);
        shown - self.offset_at(t)
    }

    pub fn from_utc(self, t: i64) -> i64 {
        t + self.offset_at(t)
    }

    /// From pairs of what the clock showed and the real time. `slack`: how much the clock
    /// may be off, in seconds.
    fn found(pairs: &[(i64, i64)], slack: i64) -> Option<Zone> {
        let offs: Vec<(i64, i64)> = pairs.iter().filter_map(|(shown, real)| Some((offset(shown - real, slack)?, *real))).collect();
        let first = offs.first()?.0;
        let here = offs.iter().all(|(o, real)| *o == Zone::Here.offset_at(*real));
        // A server on UTC is more likely than one that just happens to be equal now.
        let varies = offs.iter().any(|(o, _)| *o != first);
        Some(if here && (first != 0 || varies) { Zone::Here } else { Zone::Fixed(first) })
    }

    /// The setting in a bookmark: "" (find out), "here", or minutes ahead of UTC.
    pub fn setting(s: &str) -> Option<Zone> {
        match s.trim() {
            "" => None,
            "here" => Some(Zone::Here),
            m => m.parse::<i64>().ok().map(|m| Zone::Fixed(m * 60)),
        }
    }
}

/// The difference between a clock and UTC, rounded to one that exists somewhere.
fn offset(diff: i64, slack: i64) -> Option<i64> {
    let odd = [-570, -210, -150, 210, 270, 330, 345, 390, 525, 570, 630, 765, 825];
    let all = (-12..=14).map(|h| h * 60).chain(odd);
    let best = all.map(|m| m * 60).min_by_key(|o| (diff - o).abs())?;
    ((diff - best).abs() <= slack).then_some(best)
}

#[derive(Debug, Clone, Default)]
pub struct Clock {
    /// Of times in LIST, once known.
    pub list: Option<Zone>,
    /// Of the times MDTM tells (UTC unless we know better).
    told: Option<Zone>,
    pub told_known: bool,
    /// Set by the user.
    wanted: Option<Zone>,
    tries: u8,
}

impl Clock {
    pub fn for_server(id: &str, setting: &str) -> Clock {
        let wanted = Zone::setting(setting);
        let saved = load().get(id).copied();
        Clock { told: saved, told_known: saved.is_some() || wanted.is_some(), wanted, ..Default::default() }
    }

    pub fn told_to_utc(&self, t: i64) -> i64 {
        self.told.unwrap_or(Zone::Fixed(0)).to_utc(t)
    }

    pub fn told_from_utc(&self, t: i64) -> i64 {
        self.told.unwrap_or(Zone::Fixed(0)).from_utc(t)
    }

    pub fn listed_to_utc(&self, t: i64) -> i64 {
        self.list.or(self.wanted).or(self.told).unwrap_or(Zone::Fixed(0)).to_utc(t)
    }

    /// Times of the same files in LIST and from MDTM or MLSD.
    pub fn compare(&mut self, pairs: &[(i64, i64)]) {
        if self.list.is_some() || pairs.is_empty() {
            return;
        }
        if let (Some(w), None) = (self.wanted, self.told) {
            // The user knows what LIST shows. If MDTM shows the same, that isn't UTC.
            if w != Zone::Fixed(0) && pairs.iter().all(|(l, t)| (t - l).abs() < 60) {
                (self.told, self.list) = (Some(w), Some(w));
                return;
            }
        }
        // LIST leaves out the seconds.
        self.list = Zone::found(pairs, 90);
        self.tries += 1;
        if self.list.is_none() && self.tries >= 5 {
            self.list = Some(Zone::Fixed(0));
        }
    }

    /// MDTM of a file that was written just now.
    pub fn measured(&mut self, id: &str, shown: i64, now: i64) {
        self.told_known = true;
        // The server's clock doesn't have to be exact.
        let Some(z) = Zone::found(&[(shown, now)], 7 * 60) else { return };
        if z != self.told.unwrap_or(Zone::Fixed(0)) {
            crate::app::dbg_log(&format!("the FTP server tells local time ({z:?})"));
            (self.told, self.list) = (Some(z), None);
        }
        let mut all = load();
        if all.insert(id.to_string(), z) != Some(z) {
            if let Ok(s) = serde_json::to_string_pretty(&all) {
                let _ = crate::store::write_atomic(file(), &s);
            }
        }
    }
}

fn file() -> std::path::PathBuf {
    crate::store::config_dir().join("ftp-clocks.json")
}

fn load() -> BTreeMap<String, Zone> {
    std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        assert_eq!(offset(7200, 90), Some(7200));
        assert_eq!(offset(7200 - 59, 90), Some(7200));
        assert_eq!(offset(20_700 + 30, 90), Some(20_700)); // Nepal
        assert_eq!(offset(600, 90), None);
        assert_eq!(offset(-300, 420), Some(0));
        assert_eq!(offset(900, 420), None);
    }

    #[test]
    fn finds_the_zone() {
        let now = 1_787_000_000;
        assert_eq!(Zone::found(&[(now + 28_800, now)], 90), if Zone::Here.offset_at(now) == 28_800 { Some(Zone::Here) } else { Some(Zone::Fixed(28_800)) });
        assert_eq!(Zone::found(&[(now, now)], 90), Some(Zone::Fixed(0)));
        assert_eq!(Zone::Fixed(3600).to_utc(now + 3600), now);
        assert_eq!(Zone::Fixed(3600).from_utc(now), now + 3600);
        assert_eq!(Zone::setting("here"), Some(Zone::Here));
        assert_eq!(Zone::setting("-210"), Some(Zone::Fixed(-12_600)));
        assert_eq!(Zone::setting(""), None);
        for t in [1_767_225_600, 1_782_864_000] {
            assert_eq!(Zone::Here.to_utc(Zone::Here.from_utc(t)), t);
        }
    }

    #[test]
    fn user_setting_reveals_local_mdtm() {
        let mut c = Clock { wanted: Some(Zone::Fixed(7200)), ..Default::default() };
        c.compare(&[(1_000_000, 1_000_030)]);
        assert_eq!(c.told_to_utc(1_000_030), 1_000_030 - 7200);
        assert_eq!(c.listed_to_utc(1_000_000), 1_000_000 - 7200);
        // MDTM is right (UTC): leave it alone.
        let mut c = Clock { wanted: Some(Zone::Fixed(7200)), ..Default::default() };
        c.compare(&[(1_007_200, 1_000_030)]);
        assert_eq!(c.told_to_utc(1_000_030), 1_000_030);
        assert_eq!(c.listed_to_utc(1_007_200), 1_000_000);
    }
}
