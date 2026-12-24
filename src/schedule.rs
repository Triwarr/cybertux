//! Synchronizing again and again, at set times. They run while CyberTux is open, or from the
//! command line (`cybertux --sync`), for example started by cron.

use crate::model::Bookmark;
use crate::remote::{Remote, SharedRemote};
use crate::store;
use crate::sync::{self, Direction, Filter, LocalScan, Plan, Roots};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Datelike, Duration as Span, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every {
    Minutes(u32),
    Day { hour: u32, minute: u32 },
    /// `day`: 0 is Monday.
    Week { day: u32, hour: u32, minute: u32 },
}

pub const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl std::fmt::Display for Every {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Every::Minutes(60) => f.write_str("Every hour"),
            Every::Minutes(n) if n % 60 == 0 => write!(f, "Every {} hours", n / 60),
            Every::Minutes(n) => write!(f, "Every {n} minutes"),
            Every::Day { hour, minute } => write!(f, "Every day at {hour:02}:{minute:02}"),
            Every::Week { day, hour, minute } => write!(f, "Every {} at {hour:02}:{minute:02}", DAYS[(*day as usize).min(6)]),
        }
    }
}

impl Every {
    /// The first time after `t`.
    pub fn after<Z: TimeZone>(&self, t: DateTime<Z>) -> DateTime<Z> {
        let at = |hour: u32, minute: u32, fits: &dyn Fn(u32) -> bool| {
            let time = NaiveTime::from_hms_opt(hour.min(23), minute.min(59), 0).unwrap();
            let from = t.date_naive();
            for n in 0..=8 {
                let day = from + Span::days(n);
                if !fits(day.weekday().num_days_from_monday()) {
                    continue;
                }
                // When the clock goes forward, this time may not exist: then it's an hour later.
                let there = |add: i64| t.timezone().from_local_datetime(&(day.and_time(time) + Span::hours(add))).earliest();
                if let Some(d) = there(0).or_else(|| there(1)).filter(|d| *d > t) {
                    return d;
                }
            }
            t.clone() + Span::days(1)
        };
        match *self {
            Every::Minutes(n) => t.clone() + Span::minutes(n.max(1) as i64),
            Every::Day { hour, minute } => at(hour, minute, &|_| true),
            Every::Week { day, hour, minute } => at(hour, minute, &|d| d == day),
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub id: Uuid,
    /// Without a password: that's in the system keyring.
    pub server: Bookmark,
    pub local: PathBuf,
    pub remote: String,
    pub direction: Direction,
    pub delete: bool,
    /// What's deleted on the server is kept in a folder there.
    #[serde(default = "yes")]
    pub trash: bool,
    #[serde(default)]
    pub skip: String,
    pub every: Every,
    /// Show the changes and wait for the user.
    #[serde(default = "yes")]
    pub ask: bool,
    #[serde(default = "yes")]
    pub on: bool,
    /// When it was started last, or made.
    pub last: i64,
    /// How that went.
    #[serde(default)]
    pub said: String,
    #[serde(default)]
    pub failed: bool,
}

impl Schedule {
    pub fn next(&self) -> DateTime<Local> {
        self.every.after(Local.timestamp_opt(self.last, 0).single().unwrap_or_else(Local::now))
    }

    pub fn due(&self) -> bool {
        self.on && self.next() <= Local::now()
    }

    pub fn trash_place(&self) -> Option<String> {
        (self.delete && self.trash && self.direction == Direction::Upload).then(|| sync::trash_place(&self.remote, self.server.protocol.is_cloud()))
    }
}

fn file() -> PathBuf {
    store::config_dir().join("schedules.json")
}

pub fn load() -> Vec<Schedule> {
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Change the list. Other windows, and `cybertux --sync`, use the same one.
pub fn change<T>(f: impl FnOnce(&mut Vec<Schedule>) -> T) -> Result<T> {
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(file().with_extension("lock")).context("The schedules can't be changed")?;
    lock.lock().context("The schedules can't be changed")?;
    let mut all = match std::fs::read(file()) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{} is damaged", file().display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(anyhow::Error::from(e).context(format!("{} can't be read", file().display()))),
    };
    let r = f(&mut all);
    store::write_atomic(file(), &serde_json::to_string_pretty(&all)?)?;
    Ok(r)
}

/// Take this one: nobody else runs it then. `now`: also when it isn't its time.
pub fn take(id: Uuid, now: bool) -> Result<Option<Schedule>> {
    change(|all| {
        let s = all.iter_mut().find(|s| s.id == id && (now || s.due()))?;
        s.last = Local::now().timestamp();
        Some(s.clone())
    })
}

pub fn tell(id: Uuid, said: String, failed: bool) {
    let r = change(|all| {
        if let Some(s) = all.iter_mut().find(|s| s.id == id) {
            (s.said, s.failed) = (said, failed);
        }
    });
    if let Err(e) = r {
        crate::app::dbg_log(&format!("schedule: {e:#}"));
    }
}

/// Connect, and find out what would change. Nothing is changed yet.
pub async fn look(s: &Schedule, secret: Option<String>, cancel: Arc<AtomicBool>) -> Result<(SharedRemote, Plan, LocalScan)> {
    if !s.local.is_dir() {
        return Err(anyhow!("The folder {} isn't there. Is its disk connected?", s.local.display()));
    }
    let (r, _) = Remote::connect(&s.server, secret, None).await.map_err(|e| {
        let unknown = e.downcast_ref::<crate::sftp::HostKeyIssue>().is_some() || crate::cert::issue_of(&e).is_some();
        if unknown { e.context("Connect to this server yourself first, to check who it is") } else { e }
    })?;
    let r: SharedRemote = Arc::new(r);
    let roots = Roots { local: s.local.clone(), remote: s.remote.clone() };
    let (plan, scan) = sync::plan(r.clone(), roots, s.direction, s.delete, Filter::new(&s.skip), cancel, Arc::new(AtomicUsize::new(0))).await?;
    Ok((r, plan, scan))
}

/// Something may be wrong when so much would be deleted: an empty disk, or another folder.
pub fn suspicious(p: &Plan) -> bool {
    let gone = p.items.iter().filter(|i| i.on && i.act.is_delete() && !i.is_dir).count();
    let all = p.same + p.items.len();
    gone >= 10 && gone * 4 > all
}

/// `cybertux --sync`: those whose time it is. `all`: every one that's on. `dry`: only tell what would change.
pub async fn in_terminal(all: bool, dry: bool) -> Result<bool> {
    use crate::transfers::{Job, Queue, Request, Status, SyncJob};
    let list = load();
    if list.is_empty() {
        println!("There are no scheduled synchronizations. Make one in CyberTux: File > Synchronize…, and choose how often.");
        return Ok(true);
    }
    let mut good = true;
    let bookmarks = store::read_bookmarks().unwrap_or_default();
    let settings = store::read_settings().unwrap_or_default();
    for s in list.into_iter().filter(|s| s.on && (all || dry || s.due())) {
        println!("{} -> {}: {}", s.local.display(), s.server.display_name(), s.remote);
        let taken = if dry { Some(s) } else { take(s.id, all)? };
        // Another window was faster.
        let Some(mut s) = taken else { continue };
        if let Some(b) = bookmarks.iter().find(|b| b.id == s.server.id) {
            s.server = b.clone();
        }
        let id = s.server.id;
        let secret = tokio::task::spawn_blocking(move || store::get_secret(id)).await?;
        let (remote, plan, _) = match look(&s, secret, Default::default()).await {
            Ok(r) => r,
            Err(e) => {
                let why = crate::net::plain(&e);
                eprintln!("  {why}");
                if !dry {
                    tell(s.id, why, true);
                }
                good = false;
                continue;
            }
        };
        let gone = plan.items.iter().filter(|i| i.on && i.act.is_delete()).count();
        for i in plan.items.iter().filter(|_| dry) {
            println!("  {}{:?} {}  ({})", if i.on { "" } else { "[your choice] " }, i.act, i.rel, i.why);
        }
        let n = plan.items.iter().filter(|i| i.on).count();
        println!("  {}", if plan.items.is_empty() { "Everything is up to date".into() } else { format!("{n} changes, of which {gone} deletions") });
        if dry {
            remote.hang_up().await;
            continue;
        }
        if n == 0 {
            tell(s.id, summary(&plan), false);
        } else if s.ask || suspicious(&plan) {
            let why = if s.ask { "They wait for you: open CyberTux to look at them" } else { "Nothing was changed: it would delete so much that you should look at it in CyberTux first" };
            println!("  {why}");
            tell(s.id, format!("{n} changes. {why}"), !s.ask);
            good &= s.ask;
        } else {
            let mut q = Queue::new(1);
            let items = plan.items.into_iter().filter(|i| i.on).collect();
            let job = SyncJob { local: s.local.clone(), remote: s.remote.clone(), items, remote_dirs: plan.remote_dirs, watch: None, trash: s.trash_place() };
            let req = Request {
                remote: remote.clone(),
                job: Job::Sync(Arc::new(job)),
                overwrite: settings.overwrite,
                answers: Default::default(),
                keep_dates: true,
                temp: settings.temp_names,
                retries: settings.retries,
                done: Default::default(),
                partials: Default::default(),
                start_over: false,
                base: None,
                on_done: None,
                notify: Arc::new(|_, _| {}),
            };
            let t = q.push(&tokio::runtime::Handle::current(), req);
            while t.is_active() {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            let (said, failed) = match t.status() {
                Status::Done => (format!("{n} changes made"), false),
                Status::Failed(e) => (e, true),
                _ => ("Stopped".into(), true),
            };
            println!("  {said}");
            tell(s.id, said, failed);
            good &= !failed;
        }
        remote.hang_up().await;
    }
    Ok(good)
}

pub fn summary(p: &Plan) -> String {
    let open = p.items.iter().filter(|i| !i.on).count();
    match open {
        0 => "Everything was up to date".into(),
        1 => "Up to date, but 1 file changed on both sides: choose which one stays".into(),
        n => format!("Up to date, but {n} files changed on both sides: choose which ones stay"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    #[test]
    fn times() {
        let t = |s: &str| s.parse::<DateTime<FixedOffset>>().unwrap();
        // A Thursday.
        let now = t("2026-12-24T09:30:00+01:00");
        assert_eq!(Every::Minutes(90).after(now), t("2026-12-24T11:00:00+01:00"));
        assert_eq!(Every::Day { hour: 2, minute: 0 }.after(now), t("2026-12-25T02:00:00+01:00"));
        assert_eq!(Every::Day { hour: 9, minute: 31 }.after(now), t("2026-12-24T09:31:00+01:00"));
        // Exactly at that time it's the next day's turn.
        assert_eq!(Every::Day { hour: 9, minute: 30 }.after(now), t("2026-12-25T09:30:00+01:00"));
        assert_eq!(Every::Week { day: 3, hour: 8, minute: 0 }.after(now), t("2026-12-31T08:00:00+01:00"));
        assert_eq!(Every::Week { day: 3, hour: 10, minute: 0 }.after(now), t("2026-12-24T10:00:00+01:00"));
        assert_eq!(Every::Week { day: 0, hour: 10, minute: 0 }.after(now.with_timezone(&Utc)), t("2026-12-28T10:00:00+00:00").with_timezone(&Utc));
        assert_eq!(Every::Minutes(120).to_string(), "Every 2 hours");
        assert_eq!(Every::Week { day: 6, hour: 7, minute: 5 }.to_string(), "Every Sunday at 07:05");
    }

    #[test]
    fn suspicious_when_much_goes() {
        let item = |act, on| sync::Item { on, ..sync::Item::for_test(act) };
        let plan = |same, gone, up| Plan { same, items: (0..gone).map(|_| item(sync::Act::DeleteRemote, true)).chain((0..up).map(|_| item(sync::Act::Upload, true))).collect(), ..Default::default() };
        assert!(!suspicious(&plan(0, 9, 0)));
        assert!(suspicious(&plan(0, 10, 0)));
        assert!(!suspicious(&plan(100, 20, 5)));
        assert!(suspicious(&plan(40, 20, 5)));
    }
}
