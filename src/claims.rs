//! Names that transfers are going to use, so two transfers never pick the same one.
//!
//! A transfer looks at what's in a folder and then picks a free name. By the time it does,
//! another transfer may have put a file there. So a name stays taken, also after the
//! transfer that used it has finished, for transfers that started before that.
//!
//! (Between different windows, or people, this doesn't help. That's why a file never gets
//! its name if there's something with that name at that very moment.)

use std::collections::HashMap;
use std::sync::Mutex;

struct Taken {
    by: u64,
    /// The file is there since this moment.
    used: Option<u64>,
}

#[derive(Default)]
struct Names {
    /// Counts moments.
    clock: u64,
    /// Transfer -> when it started.
    running: HashMap<u64, u64>,
    taken: HashMap<String, Taken>,
    /// Names in lower case -> how they were written.
    spelled: HashMap<String, Vec<String>>,
}

static NAMES: Mutex<Option<Names>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Names) -> T) -> T {
    f(NAMES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

/// Windows doesn't tell a.txt and A.txt apart.
fn key(place: &str) -> String {
    if cfg!(windows) && !place.contains('|') { place.to_lowercase() } else { place.to_string() }
}

/// A transfer starts.
pub fn enter(transfer: u64) {
    with(|n| {
        n.clock += 1;
        n.running.insert(transfer, n.clock);
    });
}

/// A transfer has ended. Names it didn't get to use are free again.
pub fn leave(transfer: u64) {
    with(|n| {
        n.running.remove(&transfer);
        let oldest = n.running.values().copied().min().unwrap_or(u64::MAX);
        n.taken.retain(|_, t| match t.used {
            None => t.by != transfer,
            Some(at) => at > oldest,
        });
        if n.running.is_empty() {
            n.spelled.clear();
        }
    });
}

/// Take a name. False if another transfer has it.
pub fn claim(place: &str, transfer: u64) -> bool {
    with(|n| {
        let since = n.running.get(&transfer).copied().unwrap_or(0);
        let k = key(place);
        let free = match n.taken.get(&k) {
            None => true,
            Some(t) if t.by == transfer => return true,
            // This transfer started later, so it can see for itself whether the file is
            // (still) there.
            Some(t) => t.used.is_some_and(|at| at < since),
        };
        if free {
            n.taken.insert(k, Taken { by: transfer, used: None });
        }
        free
    })
}

/// The file is there now.
pub fn used(place: &str, transfer: u64) {
    with(|n| {
        n.clock += 1;
        let now = n.clock;
        if let Some(t) = n.taken.get_mut(&key(place)).filter(|t| t.by == transfer) {
            t.used = Some(now);
        }
        let s = n.spelled.entry(crate::sync::fold(place)).or_default();
        if !s.iter().any(|s| s == place) {
            s.push(place.to_string());
        }
    });
}

/// Did a transfer that's running, or was at the same time, put a file there whose name only
/// differs in upper and lower case (or in how accents are stored)? Many servers don't tell
/// those apart.
pub fn spelled_differently(place: &str) -> bool {
    with(|n| n.spelled.get(&crate::sync::fold(place)).is_some_and(|s| s.iter().any(|s| s != place)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_taken_long_enough() {
        enter(1);
        enter(2);
        assert!(claim("a", 1) && claim("a", 1), "the same transfer may ask again");
        assert!(!claim("a", 2));
        assert!(claim("b", 1));
        used("a", 1);
        used("b", 2); // not its own
        enter(3);
        assert!(claim("a", 3), "whoever starts later sees the file itself");
        leave(3);
        assert!(claim("a", 1));
        used("a", 1);
        leave(1);
        assert!(!claim("a", 2), "2 may have looked before the file was there");
        assert!(claim("b", 2), "never used");
        assert!(spelled_differently("A") && !spelled_differently("a"));
        leave(2);
        enter(4);
        assert!(claim("a", 4));
        leave(4);
        assert!(!spelled_differently("A"));
    }
}
