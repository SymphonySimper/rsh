//! What a script can ask about the computer and its user. No program is
//! started for any of it.
//!
//! The code for each system is chosen while running, so that all of it is
//! compiled and tested everywhere.

#![expect(
    clippy::disallowed_methods,
    reason = "a script asked, and these are small files of the system"
)]

use std::fs;
use std::path::{Path, PathBuf};

use crate::systems::Systems;

/// The same as in `target_os`.
pub fn os() -> &'static str {
    Systems::here().names().first().copied().unwrap_or("linux")
}

/// Which Linux this is, as in `nixos`.
pub fn distro() -> Option<String> {
    // In Wine, the file is there too.
    release("ID").filter(|_| os() == "linux")
}

/// The version of the system. Some, such as Arch, have none.
pub fn version() -> Option<String> {
    match os() {
        "macos" => {
            let file = "/System/Library/CoreServices/SystemVersion.plist";
            let text = fs::read_to_string(file).ok()?;
            plist_value(&text, "ProductVersion")
        }
        "windows" => {
            let dir = Path::new(&variable("SystemRoot")?).join("servicing/Version");
            let names = fs::read_dir(dir).ok()?.flatten();
            newest(names.filter_map(|entry| entry.file_name().into_string().ok()))
        }
        _ => release("VERSION_ID"),
    }
}

pub fn hostname() -> Option<String> {
    match os() {
        "macos" => {
            let file = "/Library/Preferences/SystemConfiguration/preferences.plist";
            let text = fs::read_to_string(file).ok()?;
            plist_value(&text, "HostName").or_else(|| plist_value(&text, "LocalHostName"))
        }
        "windows" => variable("COMPUTERNAME"),
        _ => {
            let files = ["/proc/sys/kernel/hostname", "/etc/hostname"];
            let mut names = files
                .iter()
                .filter_map(|file| fs::read_to_string(file).ok());
            let name = names.find(|name| !name.trim().is_empty())?;
            Some(name.trim().to_owned())
        }
    }
}

pub fn user() -> Option<String> {
    if os() == "windows" {
        return variable("USERNAME");
    }
    // Services and containers often have no variable for it.
    variable("USER")
        .or_else(|| variable("LOGNAME"))
        .or_else(|| {
            let process = fs::read_to_string("/proc/self/status").ok()?;
            user_in(&process, &fs::read_to_string("/etc/passwd").ok()?)
        })
}

/// Where programs keep the settings of this user.
pub fn config_dir() -> Option<PathBuf> {
    if os() == "windows" {
        return variable("APPDATA").map(PathBuf::from);
    }
    let set = variable("XDG_CONFIG_HOME").map(PathBuf::from);
    // Others are to be ignored, as they mean something else in each directory.
    set.filter(|dir| dir.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".config")))
}

/// Whether the user has not turned off colours, as <https://no-color.org> says.
pub fn wants_colour() -> bool {
    variable("NO_COLOR").is_none()
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// A value in the file where a Linux says what it is.
fn release(key: &str) -> Option<String> {
    let files = ["/etc/os-release", "/usr/lib/os-release"];
    let text = files
        .iter()
        .find_map(|file| fs::read_to_string(file).ok())?;
    release_value(&text, key)
}

fn release_value(text: &str, key: &str) -> Option<String> {
    let mut lines = text.lines();
    let value = lines.find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))?;
    let value = value.trim().trim_matches(['"', '\'']);
    Some(value.to_owned()).filter(|value| !value.is_empty())
}

/// The text after a key in one of the settings of macOS.
fn plist_value(text: &str, key: &str) -> Option<String> {
    let (_, after) = text.split_once(&format!("<key>{key}</key>"))?;
    let (value, _) = after
        .trim_start()
        .strip_prefix("<string>")?
        .split_once('<')?;
    Some(value.to_owned()).filter(|value| !value.is_empty())
}

/// The newest version of these, without the number of the last update.
fn newest(names: impl Iterator<Item = String>) -> Option<String> {
    let numbers = |name: String| -> Option<Vec<u32>> {
        let numbers = name.split('.').map(|part| part.parse().ok());
        numbers.collect::<Option<_>>()
    };
    let newest = names.filter_map(numbers).max()?;
    let parts = newest.iter().take(3).map(u32::to_string);
    Some(parts.collect::<Vec<_>>().join("."))
}

/// The user that a process belongs to, from what Linux says about it.
fn user_in(process: &str, users: &str) -> Option<String> {
    let ids = process.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    // The second is the one that counts.
    let id = ids.split_whitespace().nth(1)?;
    let mut users = users.lines().map(|line| line.split(':'));
    users.find_map(|mut parts| {
        let name = parts.next()?;
        (parts.nth(1)? == id).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_systems_write() {
        let linux = "NAME=NixOS\nVERSION_ID=\"26.05\"\nID=nixos\nBUILD_ID=\n";
        let value = |key| release_value(linux, key);
        assert_eq!(value("ID").as_deref(), Some("nixos"));
        assert_eq!(value("VERSION_ID").as_deref(), Some("26.05"));
        assert_eq!((value("BUILD_ID"), value("VERSION")), (None, None));

        let mac = "<dict>\n\t<key>ProductVersion</key>\n\t<string>15.2</string>\n</dict>";
        assert_eq!(plist_value(mac, "ProductVersion").as_deref(), Some("15.2"));
        assert_eq!(plist_value(mac, "HostName"), None);

        let windows = ["10.0.9200.1", "10.0.22621.2506", "x"];
        let windows = newest(windows.map(str::to_owned).into_iter());
        assert_eq!(windows.as_deref(), Some("10.0.22621"));

        let users = "root:x:0:0::/root:/bin/sh\nsam:x:1000:100::/home/sam:/bin/sh\n";
        let process = "Name:\tx\nUid:\t0\t1000\t1000\t1000\n";
        assert_eq!(user_in(process, users).as_deref(), Some("sam"));
    }

    #[test]
    fn knows_this_computer() {
        assert!(hostname().is_some() && config_dir().is_some());
        assert!(user().is_some());
    }
}
