//! Source positions and error messages.

use std::fmt::Write;

use crate::compile::closest;

/// A byte range in the script.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    /// The range from the start of `self` to the end of `other`.
    pub fn to(self, other: Self) -> Self {
        Self {
            start: self.start,
            end: other.end,
        }
    }
}

/// A mistake found in a script, or a failure while running it.
#[derive(Clone, Debug)]
pub struct Diag {
    pub span: Span,
    pub message: String,
    pub help: Option<String>,
    /// More input could fix this, such as a missing `}`.
    pub incomplete: bool,
}

impl Diag {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            help: None,
            incomplete: false,
        }
    }

    pub fn incomplete(mut self) -> Self {
        self.incomplete = true;
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Adds the known name that was probably meant, if there is one.
    pub fn suggest<'a>(self, name: &str, known: impl IntoIterator<Item = &'a str>) -> Self {
        match closest(name, known) {
            Some(near) => self.help(format!("did you mean `{near}`?")),
            None => self,
        }
    }

    /// Formats the message with the line it points at.
    pub fn render(&self, file: &str, src: &str) -> String {
        let start = (self.span.start as usize).min(src.len());
        let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[start..].find('\n').map_or(src.len(), |i| start + i);
        let number = src[..start].matches('\n').count() + 1;
        let column = src[line_start..start].chars().count() + 1;
        let line = src[line_start..line_end].trim_end();
        let end = (self.span.end as usize).clamp(start, line_end);
        let width = src[start..end].chars().count().max(1);
        let gutter = " ".repeat(number.to_string().len());
        // Keep tabs so the marker lines up with the source line.
        let indent: String = src[line_start..start]
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();

        let mut out = format!("error: {}\n", self.message);
        let _ = writeln!(out, "{gutter}--> {file}:{number}:{column}");
        let _ = writeln!(out, "{gutter} |");
        let _ = writeln!(out, "{number} | {line}");
        let _ = writeln!(out, "{gutter} | {indent}{}", "^".repeat(width));
        if let Some(help) = &self.help {
            let _ = writeln!(out, "{gutter} = help: {help}");
        }
        out
    }
}
