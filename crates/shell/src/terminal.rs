//! Tells the terminal what the shell is doing, for the title of its window and
//! for new tabs, which then open in the same directory.

use std::io::{self, Write};
use std::path::Path;
use std::sync::LazyLock;

use rsh_core::facts;

use crate::prompt::shorten_home;

/// The longest title: tabs show much less.
const LONGEST: usize = 100;

/// Called before each prompt. This only gets ready, as the prompt sends it.
pub fn is_waiting() {
    let Ok(dir) = std::env::current_dir() else {
        return;
    };
    if understands() {
        let place = place(&dir, facts::os() == "windows");
        print!("{}{place}", title(&shorten_home(&dir)));
    }
}

/// Called before a line runs.
pub fn is_running(line: &str) {
    if understands() {
        print!("{}", title(line));
        // Without it, a title is late, and nothing else is wrong.
        let _ = io::stdout().flush();
    }
}

/// Some would show the text instead. On Windows, `TERM` is usually not set.
fn understands() -> bool {
    !matches!(std::env::var("TERM").as_deref(), Ok("dumb" | "linux"))
}

fn title(text: &str) -> String {
    let text = text.trim().lines().next().unwrap_or_default();
    // Any other could end the title early, and start something else.
    let safe = text.chars().filter(|c| !c.is_control()).take(LONGEST);
    format!("\x1b]2;{}\x1b\\", safe.collect::<String>())
}

/// Terminals have two ways to be told the directory. Most take an address.
/// Windows Terminal has one of its own, which others show as a message.
fn place(dir: &Path, windows: bool) -> String {
    if windows && std::env::var_os("TERM_PROGRAM").is_none() {
        let dir = dir.display().to_string();
        let safe: String = dir.chars().filter(|c| !c.is_control()).collect();
        return format!("\x1b]9;9;\"{safe}\"\x1b\\");
    }
    // With the name of the computer, a terminal knows if it is another one.
    static HOST: LazyLock<String> = LazyLock::new(|| facts::hostname().unwrap_or_default());
    let mut out = format!("\x1b]7;file://{}", *HOST);
    if windows {
        out.push('/');
    }
    for &byte in dir.as_os_str().as_encoded_bytes() {
        match byte {
            b'\\' if windows => out.push('/'),
            b'/' | b':' | b'-' | b'.' | b'_' | b'~' => out.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => out.push(byte.into()),
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out + "\x1b\\"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_nothing_else() {
        assert_eq!(title(" make \x07\x1b]x\nmore"), "\x1b]2;make ]x\x1b\\");
        assert_eq!(title(&"é".repeat(200)).chars().count(), LONGEST + 6);
        let sent = place(Path::new("/a b/é\x1b"), false);
        assert!(sent.starts_with("\x1b]7;file://"), "{sent:?}");
        assert!(sent.ends_with("/a%20b/%C3%A9%1B\x1b\\"), "{sent:?}");
    }
}
