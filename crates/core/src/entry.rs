//! Commands of a script: its `pub fn`s, or a `main` with parameters. Their
//! parameters are the arguments, and their comments are the help.

use std::fmt::Write;
use std::path::Path;

use crate::compile::closest;
use crate::paths;
use crate::value::Value;

/// A function that can be started from outside.
#[derive(Debug)]
pub struct Entry {
    /// As it is typed: `build-all` for `build_all`.
    pub name: String,
    /// The comment before it.
    pub about: String,
    pub(crate) func: u16,
    pub(crate) params: Vec<Input>,
}

/// A parameter.
#[derive(Debug)]
pub(crate) struct Input {
    pub name: String,
    pub kind: Kind,
    pub default: Option<Value>,
}

/// What text can become.
#[derive(Debug)]
pub(crate) enum Kind {
    Bool,
    Int,
    Float,
    Str,
    Path,
    /// The variants of an enum, as they are typed.
    Choice(Vec<(String, u16)>),
    Option(Box<Kind>),
    /// Takes the rest.
    List(Box<Kind>),
}

/// How a name is typed: `dry-run` for `dry_run`, and `mac-os` for `MacOs`.
pub(crate) fn typed(name: &str) -> String {
    let mut out = String::new();
    let mut small = false;
    for c in name.chars() {
        if small && c.is_uppercase() {
            out.push('-');
        }
        small = c.is_lowercase() || c.is_ascii_digit();
        out.extend(if c == '_' { '-' } else { c }.to_lowercase());
    }
    out
}

impl Kind {
    /// Reads a value. Relative paths start at `from`.
    fn read(&self, text: &str, from: Option<&Path>) -> Result<Value, String> {
        let expected = |what: &str| format!("must be {what}, not `{text}`");
        Ok(match self {
            Self::Bool => match text {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => return Err(expected("`true` or `false`")),
            },
            Self::Int => {
                let value = text.parse().map_err(|_| expected("a whole number"))?;
                Value::Int(value)
            }
            Self::Float => {
                let value: Option<f64> = text.parse().ok();
                let value = value.filter(|value| value.is_finite());
                Value::Float(value.ok_or_else(|| expected("a number"))?)
            }
            Self::Str => Value::str(text),
            Self::Path => {
                let path = paths::new(text)?;
                let path = from.map_or_else(|| path.clone(), |from| from.join(&path));
                Value::str(path.to_string_lossy())
            }
            Self::Choice(all) => match all.iter().find(|(name, _)| name == text) {
                Some((_, tag)) => Value::Tag(*tag),
                None => {
                    let names = || all.iter().map(|(name, _)| name.as_str());
                    let known: Vec<&str> = names().collect();
                    let mut message = expected(&format!("one of {}", known.join(", ")));
                    suggest(&mut message, "", closest(text, names()));
                    return Err(message);
                }
            },
            // Stored without the `Some`.
            Self::Option(inner) | Self::List(inner) => inner.read(text, from)?,
        })
    }

    /// What can be typed, if that is one of a few.
    fn choices(&self) -> &[(String, u16)] {
        match self {
            Self::Choice(all) => all,
            Self::Option(inner) | Self::List(inner) => inner.choices(),
            _ => &[],
        }
    }

    /// A value as it is typed.
    fn show(&self, value: &Value) -> String {
        match (self, value) {
            (Self::Option(inner), value) => inner.show(value),
            (Self::List(inner), Value::List(items)) => {
                let items: Vec<String> = items.iter().map(|item| inner.show(item)).collect();
                items.join(" ")
            }
            (Self::Choice(all), Value::Tag(tag)) => {
                let name = all.iter().find(|(_, other)| other == tag);
                name.map_or_else(String::new, |(name, _)| name.clone())
            }
            (_, Value::None) => String::new(),
            (_, value) => {
                let mut out = String::new();
                value.show(&[], &mut out);
                out
            }
        }
    }
}

impl Input {
    pub fn is_required(&self) -> bool {
        self.default.is_none() && !matches!(self.kind, Kind::Bool | Kind::Option(_) | Kind::List(_))
    }

    /// The value if it is left out.
    fn missing(&self) -> Option<Value> {
        self.default.clone().or(match self.kind {
            Kind::Bool => Some(Value::Bool(false)),
            Kind::Option(_) => Some(Value::None),
            Kind::List(_) => Some(Value::list(Vec::new())),
            _ => None,
        })
    }

    fn usage(&self) -> String {
        let name = &self.name;
        match self.kind {
            Kind::Bool => format!("[--{name}]"),
            Kind::List(_) => format!("[{name}...]"),
            _ if self.is_required() => format!("<{name}>"),
            _ => format!("[{name}]"),
        }
    }

    fn about(&self) -> String {
        let choices = self.kind.choices().iter().map(|(name, _)| name.as_str());
        let mut about = choices.collect::<Vec<_>>().join(", ");
        if about.is_empty() {
            let kind = match &self.kind {
                Kind::Option(inner) | Kind::List(inner) => inner,
                kind => kind,
            };
            about += match kind {
                Kind::Int => "a whole number",
                Kind::Float => "a number",
                Kind::Path => "a path",
                Kind::Bool => "",
                _ => "text",
            };
        }
        let default = self.default.as_ref().map(|value| self.kind.show(value));
        match (&self.kind, default.as_deref()) {
            (Kind::Bool, Some("true")) => "on, unless `=false` follows".to_owned(),
            (Kind::Bool, _) | (_, None | Some("")) => about,
            (_, Some(default)) => format!("{about} [without it: {default}]"),
        }
    }
}

impl Entry {
    /// As in `build <target> [--release]`.
    pub fn usage(&self) -> String {
        self.usage_as(&self.name)
    }

    fn usage_as(&self, called: &str) -> String {
        let mut out = called.to_owned();
        for input in &self.params {
            let _ = write!(out, " {}", input.usage());
        }
        out
    }

    /// The first line of its comment.
    pub fn summary(&self) -> &str {
        self.about.lines().next().unwrap_or_default()
    }

    /// `called` is what is typed before the arguments.
    fn help(&self, called: &str) -> String {
        let mut out = format!("Usage: {}\n", self.usage_as(called));
        if !self.about.is_empty() {
            let _ = write!(out, "\n{}\n", self.about);
        }
        let rows: Vec<_> = self.options().collect();
        if !rows.is_empty() {
            out.push('\n');
            out += &table(rows.iter().map(|(name, about)| (&**name, &**about)));
        }
        if self.params.iter().any(|p| !matches!(p.kind, Kind::Bool)) {
            out += "\nThe name of an option can be left out, if they are in this order.\n";
        }
        out
    }

    /// The options and what they do, for completion.
    pub fn options(&self) -> impl Iterator<Item = (String, String)> {
        let inputs = self.params.iter();
        inputs.map(|input| (format!("--{}", input.name), input.about()))
    }

    /// What the next argument can be, for completion, after `args`. `None` if
    /// it can be anything.
    pub fn choices(&self, args: &[String]) -> Option<Vec<&str>> {
        let mut free = self.params.iter().filter(|p| !matches!(p.kind, Kind::Bool));
        let mut named = Vec::new();
        let mut count = 0;
        let mut last = None;
        for arg in args {
            let before = last.take();
            if before.is_some() {
                continue;
            }
            match arg.strip_prefix("--") {
                Some(name) => {
                    let name = name.split_once('=').map_or(name, |(name, _)| name);
                    named.push(name);
                    let input = self.params.iter().find(|p| p.name == name);
                    last = input.filter(|p| !arg.contains('=') && !matches!(p.kind, Kind::Bool));
                }
                None => count += 1,
            }
        }
        let next = last.or_else(|| {
            let mut left = free.by_ref().filter(|p| !named.contains(&&*p.name));
            loop {
                let input = left.next()?;
                if count == 0 || matches!(input.kind, Kind::List(_)) {
                    return Some(input);
                }
                count -= 1;
            }
        })?;
        let choices = next.kind.choices();
        (!choices.is_empty()).then(|| choices.iter().map(|(name, _)| name.as_str()).collect())
    }

    /// Reads the arguments, or the wish for help. `called` is what is typed
    /// before them.
    pub(crate) fn ask(
        &self,
        called: &str,
        args: &[String],
        from: Option<&Path>,
    ) -> Result<Asked, String> {
        let mut options = args.iter().take_while(|arg| *arg != "--");
        if options.any(|arg| wants_help(arg)) {
            return Ok(Asked::Help(self.help(called)));
        }
        let values = self.read(args, from);
        let values = values.map_err(|e| format!("{e}\nusage: {}", self.usage_as(called)))?;
        Ok(Asked::Run(values))
    }

    /// Turns arguments into values for the function, or says what is wrong.
    fn read(&self, args: &[String], from: Option<&Path>) -> Result<Vec<Value>, String> {
        let mut values: Vec<Option<Value>> = self.params.iter().map(|_| None).collect();
        let mut free = Vec::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                free.extend(args.by_ref());
                break;
            }
            // `-5` is a number, and `-` often stands for the input.
            let short = arg.strip_prefix('-').unwrap_or_default();
            if !short.starts_with(|c: char| !c.is_ascii_digit() && c != '.') {
                free.push(arg);
                continue;
            }
            let (name, value) = match arg.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (arg.as_str(), None),
            };
            let known = || self.params.iter().map(|p| p.name.as_str());
            let plain = name.strip_prefix("--");
            let Some(at) = known().position(|known| Some(known) == plain) else {
                let mut message = format!("unknown option `{name}`");
                let near = closest(name.trim_start_matches('-'), known());
                suggest(&mut message, "--", near);
                return Err(message);
            };
            let input = &self.params[at];
            let text = match (value, &input.kind) {
                (Some(value), _) => value,
                (None, Kind::Bool) => "true",
                (None, _) => {
                    let next = args.next();
                    next.ok_or_else(|| format!("`{name}` needs a value"))?
                }
            };
            input.add(&mut values[at], text, from)?;
        }
        let mut free = free.into_iter();
        for (input, value) in self.params.iter().zip(&mut values) {
            if value.is_some() || matches!(input.kind, Kind::Bool) {
                continue;
            }
            for text in free.by_ref() {
                input.add(value, text, from)?;
                if !matches!(input.kind, Kind::List(_)) {
                    break;
                }
            }
        }
        if let Some(extra) = free.next() {
            return Err(format!("nothing takes the argument `{extra}`"));
        }
        let inputs = self.params.iter().zip(values);
        let values = inputs.map(|(input, value)| {
            let value = value.or_else(|| input.missing());
            value.ok_or_else(|| format!("`{}` is missing", input.name))
        });
        values.collect()
    }
}

/// What the arguments ask for.
pub(crate) enum Asked {
    /// The function, with these values.
    Run(Vec<Value>),
    Help(String),
}

pub(crate) fn wants_help(arg: &str) -> bool {
    arg == "--help" || arg == "-h"
}

impl Input {
    /// Sets the value, or adds one more to a list.
    fn add(&self, to: &mut Option<Value>, text: &str, from: Option<&Path>) -> Result<(), String> {
        let value = self.kind.read(text, from);
        let value = value.map_err(|message| match self.kind {
            // Says so itself.
            Kind::Path => message,
            _ => format!("`{}` {message}", self.name),
        })?;
        if matches!(self.kind, Kind::List(_)) {
            let mut items = match to.take() {
                Some(Value::List(items)) => std::rc::Rc::unwrap_or_clone(items),
                _ => Vec::new(),
            };
            items.push(value);
            *to = Some(Value::list(items));
        } else if to.replace(value).is_some() {
            return Err(format!("`{}` is given twice", self.name));
        }
        Ok(())
    }
}

/// Adds the name that was probably meant.
pub(crate) fn suggest(message: &mut String, before: &str, near: Option<&str>) {
    if let Some(near) = near {
        let _ = write!(message, ": did you mean `{before}{near}`?");
    }
}

/// Names, with what they do next to them.
pub(crate) fn table<'a>(rows: impl Iterator<Item = (&'a str, &'a str)> + Clone) -> String {
    let width = rows.clone().map(|(name, _)| name.chars().count()).max();
    let width = width.unwrap_or_default();
    let mut out = String::new();
    for (name, about) in rows {
        let line = format!("  {name:width$}  {about}");
        out += line.trim_end();
        out.push('\n');
    }
    out
}
