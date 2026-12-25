//! How long something took, written for people.

use std::time::Duration;

/// As in `35ms`, `2.5s` and `1h 20m`: nobody needs more of a long time.
pub fn show(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0 if time.as_millis() < 10 => format!("{:.1}ms", time.as_secs_f64() * 1000.0),
        0 => format!("{}ms", time.as_millis()),
        1..10 => format!("{:.1}s", time.as_secs_f64()),
        10..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_matters() {
        for (millis, text) in [
            (0, "0.0ms"),
            (7, "7.0ms"),
            (340, "340ms"),
            (2_460, "2.5s"),
            (59_999, "59s"),
            (1_205_000, "20m 5s"),
            (4_800_000, "1h 20m"),
        ] {
            assert_eq!(show(Duration::from_millis(millis)), text);
        }
    }
}
