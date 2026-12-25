//! The time of day, for the prompt.
//!
//! Rust only knows the time in Greenwich, so a program of the system says what
//! it is here. It runs in a thread, and only once in a quarter of an hour, as
//! no clock on Earth changes at another moment.

use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rsh_core::facts;

use crate::tasks::apart;

const DAY: u64 = 24 * 60;
const QUARTER: u64 = 15;

static ZONE: Mutex<Zone> = Mutex::new(Zone {
    ahead: None,
    asked: None,
    coming: false,
});

struct Zone {
    /// How many minutes clocks here are ahead of Greenwich, below a day.
    ahead: Option<u64>,
    /// The quarter in which someone last asked.
    asked: Option<u64>,
    coming: bool,
}

/// Minutes since 1970, in Greenwich.
pub fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_secs() / 60)
}

/// What clocks here show at a time. `None` if that is not known, or not yet.
pub fn show(time: u64) -> Option<String> {
    let mut zone = zone();
    if !zone.coming && zone.asked != Some(time / QUARTER) {
        zone.asked = Some(time / QUARTER);
        zone.coming = true;
        std::thread::spawn(|| {
            let ahead = ask();
            let mut zone = self::zone();
            zone.ahead = ahead.or(zone.ahead);
            zone.coming = false;
        });
    }
    let here = (time + zone.ahead?) % DAY;
    Some(format!("{:02}:{:02}", here / 60, here % 60))
}

/// Whether the answer may still change.
pub fn is_coming() -> bool {
    zone().coming
}

fn zone() -> MutexGuard<'static, Zone> {
    ZONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[expect(clippy::disallowed_methods, reason = "only called in a thread")]
fn ask() -> Option<u64> {
    let mut command = if facts::os() == "windows" {
        let mut command = Command::new("cmd");
        command.args(["/d", "/c", "echo %TIME%"]);
        command
    } else {
        let mut command = Command::new("date");
        command.arg("+%H:%M");
        command
    };
    apart(&mut command);
    let command = command.stdin(Stdio::null()).stderr(Stdio::null());
    let output = command.output().ok()?.stdout;
    ahead(&String::from_utf8_lossy(&output), now())
}

/// Compares what a clock here shows with the time in Greenwich.
fn ahead(here: &str, now: u64) -> Option<u64> {
    let mut numbers = here
        .split(|c: char| !c.is_ascii_digit())
        .filter(|number| !number.is_empty())
        .map(str::parse::<u64>);
    let (hours, minutes) = (numbers.next()?.ok()?, numbers.next()?.ok()?);
    let ahead = (hours * 60 + minutes + DAY - now % DAY) % DAY;
    // Between the two, a minute may have passed.
    Some((ahead + QUARTER / 2) / QUARTER * QUARTER % DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_zone() {
        let noon = 20_000 * DAY + 12 * 60;
        for (here, wanted) in [
            ("12:00\n", 0),
            ("11:59\n", 0),
            // India, Nepal and New York.
            ("17:30\n", 330),
            ("17:45\n", 345),
            ("07:01\n", DAY - 300),
            // As Windows writes it, in English and in German.
            (" 7:00:02.45\r\n", DAY - 300),
            ("13:00:02,45\r\n", 60),
        ] {
            assert_eq!(ahead(here, noon), Some(wanted), "{here}");
        }
        assert_eq!(ahead("what?", noon), None);
    }

    #[test]
    fn the_system_knows_the_time() {
        assert!(ask().is_some());
    }
}
