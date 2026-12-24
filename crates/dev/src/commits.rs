//! The form of commit messages, as in the Linux kernel.

const WIDTH: usize = 75;

/// What is wrong with a message. `subject_of` finds a commit by its hash.
pub fn mistakes(
    message: &str,
    areas: &[String],
    subject_of: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut refuse = |wrong: bool, why: String| {
        if wrong {
            found.push(why);
        }
    };
    let mut lines = message.lines();
    let subject = lines.next().unwrap_or_default();
    let (area, what) = subject.split_once(": ").unwrap_or_default();
    refuse(
        !areas.iter().any(|known| known == area) || what.trim().is_empty(),
        format!("start the subject with an area: {}", areas.join(", ")),
    );
    let mut start = what.chars();
    refuse(
        // `AGENTS.md` and the like stay as they are.
        start.next().is_some_and(char::is_uppercase)
            && start.next().is_some_and(char::is_lowercase),
        "no capital after the colon".to_owned(),
    );
    refuse(
        subject.ends_with('.'),
        "no full stop after the subject".to_owned(),
    );
    let length = subject.chars().count();
    refuse(
        length > WIDTH,
        format!("the subject has {length} characters, more than {WIDTH}"),
    );
    refuse(
        lines.next().is_some_and(|line| !line.is_empty()),
        "leave the second line empty".to_owned(),
    );
    refuse(
        lines
            .clone()
            .all(|line| line.is_empty() || is_trailer(line)),
        "say in the body why the change is needed".to_owned(),
    );
    for line in lines {
        refuse(
            line.starts_with("Signed-off-by:"),
            "only the person themselves can sign off".to_owned(),
        );
        if let Some(fixes) = line.strip_prefix("Fixes:") {
            refuse(
                !is_fix(fixes, &subject_of),
                format!(
                    "`{line}` names no commit: write `Fixes: <12-character hash> (\"<subject>\")`"
                ),
            );
            continue;
        }
        // Nothing can wrap a long address.
        let long = line.chars().count() > WIDTH && line.contains(' ');
        refuse(long, format!("wrap at {WIDTH} columns: {line}"));
    }
    found
}

/// `Co-Authored-By: ...`
fn is_trailer(line: &str) -> bool {
    line.split_once(": ").is_some_and(|(key, _)| {
        key.starts_with(|c: char| c.is_ascii_uppercase())
            && key.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
    })
}

fn is_fix(text: &str, subject_of: impl Fn(&str) -> Option<String>) -> bool {
    let Some((hash, subject)) = text.trim().split_once(' ') else {
        return false;
    };
    let subject = subject
        .strip_prefix("(\"")
        .and_then(|s| s.strip_suffix("\")"));
    hash.len() == 12
        && hash.chars().all(|c| c.is_ascii_hexdigit())
        && subject.is_some_and(|subject| subject_of(hash).as_deref() == Some(subject))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(message: &str) -> usize {
        let known = |hash: &str| (hash == "0123456789ab").then(|| "core: add it".to_owned());
        mistakes(message, &["core".to_owned(), "repo".to_owned()], known).len()
    }

    #[test]
    fn accepts_good_ones() {
        for good in [
            "core: do it\n\nIt was missing.\n\nCo-Authored-By: a <b>",
            "repo: AGENTS.md is new\n\nIt was missing.",
            "core: do it\n\nIt broke.\n\nFixes: 0123456789ab (\"core: add it\")",
        ] {
            assert_eq!(count(good), 0, "{good}");
        }
        let address = format!("core: do it\n\nSee\nhttps://{}", "a".repeat(80));
        assert_eq!(count(&address), 0);
    }

    #[test]
    fn refuses_bad_ones() {
        for bad in [
            "feat: do it\n\nWhy.",
            "do it\n\nWhy.",
            "core: Do it\n\nWhy.",
            "core: do it.\n\nWhy.",
            "core: do it",
            "core: do it\n\nCo-Authored-By: a <b>",
            "core: do it\nmore\n\nWhy.",
            "core: do it\n\nWhy.\n\nSigned-off-by: a <b>",
            "core: do it\n\nWhy.\n\nFixes: 0123456789ab (\"core: other\")",
            "core: do it\n\nWhy.\n\nFixes: ffffffffffff (\"core: add it\")",
            "core: do it\n\nWhy.\n\nFixes: #12",
            &format!("core: {}\n\nWhy.", "a".repeat(80)),
            &format!("core: do it\n\n{}", "word ".repeat(20)),
        ] {
            assert_eq!(count(bad), 1, "{bad}");
        }
    }
}
