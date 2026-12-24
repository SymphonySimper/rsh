//! What `help` shows.

use rsh_core::{Failed, reference};

use crate::commands::{COMMANDS, FILES, KEYS};

/// How to use one of the shell's own commands.
pub(super) fn about_command(name: &str) -> Option<String> {
    let (_, usage, about) = COMMANDS.iter().find(|(own, ..)| *own == name)?;
    let usage = format!("{name} {usage}");
    Some(format!("{}\n  {about}\n", usage.trim_end()))
}

/// Explains built-in functions, and methods as `len` or `str.len`,
/// and lists what is in a module.
pub(super) fn help_about(names: &[String]) -> Result<String, Failed> {
    let mut out = String::new();
    for name in names {
        let parts = name.split_once("::").or_else(|| name.split_once('.'));
        let (owner, short) = parts.unwrap_or(("", name));
        let before = out.len();
        for group in reference::groups() {
            let wanted = owner.is_empty() || owner == group.owner;
            for item in group.items.iter().filter(|i| wanted && i.name == short) {
                out += &format!("{}\n", item.signature(group.owner));
                for line in item.text().lines().filter(|line| !line.starts_with("```")) {
                    out += format!("  {line}").trim_end();
                    out.push('\n');
                }
            }
        }
        for (item, about) in reference::members(name) {
            let item = reference::full_name(name, item);
            out += &format!("  {item:<22} {about}\n");
        }
        out += &about_command(name).unwrap_or_default();
        for (own, _, about) in FILES.iter().filter(|(own, ..)| own == name) {
            out += &format!("{own}\n  {about}\n");
        }
        if out.len() == before {
            return Err((format!("nothing is known about `{name}`"), 1));
        }
    }
    Ok(out)
}

pub(super) fn help(disabled: &[String]) -> String {
    let is_on = |name: &str| !disabled.iter().any(|off| off == name);
    let mut out = "Type a program and its arguments, or code such as `let x = 1;`.\n\n".to_owned();
    out += "Functions are in modules: `help fs` shows what is in one.\n\n";
    for (module, about) in reference::modules() {
        out += &format!("  {module:<22} {about}\n");
    }
    out.push('\n');
    for (name, usage, about) in COMMANDS.iter().filter(|(name, ..)| is_on(name)) {
        out += &format!("  {:<22} {about}\n", format!("{name} {usage}"));
    }
    out.push('\n');
    for (name, _, about) in FILES.iter().filter(|(name, ..)| is_on(name)) {
        out += &format!("  {name:<22} {about}\n");
    }
    out.push('\n');
    for (key, about) in KEYS {
        out += &format!("  {key:<22} {about}\n");
    }
    out
}
