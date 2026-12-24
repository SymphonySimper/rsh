//! Reads what `--help` shows.

use super::Flag;
use super::pages::{option_names, shorten};

/// Finds options and commands in the output of `--help`.
pub(super) fn parse_help(text: &str) -> (Vec<Flag>, Vec<Flag>) {
    let (mut flags, mut commands): (Vec<Flag>, Vec<Flag>) = (Vec::new(), Vec::new());
    let mut in_commands = false;
    // Descriptions may start on the line after.
    let mut waiting = 0;
    for line in text.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if trimmed.is_empty() {
            waiting = 0;
            continue;
        }
        if indent == 0 {
            in_commands = trimmed.to_lowercase().contains("commands");
            waiting = 0;
            continue;
        }
        // Two spaces separate a name from its description.
        let (name, help) = trimmed.split_once("  ").unwrap_or((trimmed, ""));
        let names = option_names(name);
        if !names.is_empty() {
            waiting = if help.is_empty() { names.len() } else { 0 };
            for name in names {
                if !flags.iter().any(|flag| flag.name == name) {
                    let help = shorten(help);
                    flags.push(Flag { name, help });
                }
            }
        } else if waiting > 0 {
            for flag in flags.iter_mut().rev().take(waiting) {
                flag.help = shorten(trimmed);
            }
            waiting = 0;
        } else if in_commands && indent <= 8 && !help.is_empty() {
            let name = name.split([',', ' ', ':']).next().unwrap_or_default();
            let valid = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            if !name.is_empty() && name.chars().all(valid) {
                commands.push(Flag {
                    name: name.to_owned(),
                    help: shorten(help),
                });
            }
        }
    }
    (flags, commands)
}

/// Splits a request's arguments, in which quotes keep spaces.
pub(super) fn arguments(rest: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in rest.trim().chars() {
        match c {
            _ if escaped => {
                word.push(c);
                escaped = false;
            }
            '\\' => {
                word.push(c);
                escaped = true;
            }
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}
