//! What scripts can do with a path that needs no file system, plus links.
//!
//! A path is text with the separators of this system. Only the checker tells
//! paths and text apart, so using a path costs nothing extra.

#![expect(
    clippy::disallowed_methods,
    reason = "a script or a command asked for these files"
)]

use std::io;
use std::path::{Component, Path, PathBuf, is_separator};

/// Names that Windows keeps for devices, whatever the extension.
const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Uses the separators of this system, and drops those that mean nothing.
pub fn tidy(path: &Path) -> PathBuf {
    path.components().collect()
}

/// A path with `/`, with the separators of this system.
pub fn native(path: String) -> String {
    if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path
    }
}

/// With `/` between the parts.
pub fn to_unix(path: &str) -> String {
    // Elsewhere a `\` is part of a name.
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

/// Reads a path as written in a script, or says why it is not one.
pub fn new(text: &str) -> Result<PathBuf, String> {
    if text.is_empty() {
        // `remove_dir_all(path(dir))` with nothing in `dir` must not do anything.
        return Err("a path cannot be empty".to_owned());
    }
    if text.contains('\0') {
        return Err("a path cannot contain a null character".to_owned());
    }
    Ok(tidy(Path::new(text)))
}

/// `left / right`.
pub fn join(left: &str, right: &str) -> Result<PathBuf, String> {
    let more = new(right)?;
    // The right side would replace the left one, which is never meant.
    if is_rooted(&more) {
        return Err(format!(
            "`{right}` starts at the root, so nothing can be before it"
        ));
    }
    Ok(tidy(&Path::new(left).join(more)))
}

/// Whether a path does not depend on where it is used, at least in part:
/// Windows also has `C:name` and `\name`.
pub fn is_rooted(path: &Path) -> bool {
    let first = path.components().next();
    matches!(first, Some(Component::RootDir | Component::Prefix(_)))
}

/// The directory around it. A lone name is in `.`, which itself has none.
pub fn parent(path: &str) -> Option<&Path> {
    let path = Path::new(path);
    if path.file_name().is_none() && !path.has_root() {
        return None;
    }
    let parent = path.parent()?;
    Some(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })
}

/// Replaces the last part. Fails if there is none, or the new one is not one.
pub fn with_file_name(path: &str, name: &str) -> Result<PathBuf, String> {
    let old = Path::new(path);
    if old.file_name().is_none() {
        return Err(format!("`{path}` has no name to replace"));
    }
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['\0'])
        || name.contains(is_separator)
    {
        return Err(format!("`{name}` is not a name"));
    }
    Ok(old.with_file_name(name))
}

/// Replaces the extension, or removes it if the new one is empty.
pub fn with_extension(path: &str, extension: &str) -> Result<PathBuf, String> {
    let old = Path::new(path);
    if old.file_name().is_none() {
        return Err(format!("`{path}` has no name to add an extension to"));
    }
    // Both `txt` and `.txt` are clear.
    let extension = extension.strip_prefix('.').unwrap_or(extension);
    if extension.contains('\0') || extension.contains(is_separator) {
        return Err(format!("`{extension}` is not an extension"));
    }
    Ok(old.with_extension(extension))
}

/// Works out `.` and `..` from the text alone.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                // There is nothing above the root.
                Some(Component::RootDir) => {}
                _ => out.push(".."),
            },
            part => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// The way from `base` to `path`, from the text alone.
pub fn relative_to(path: &str, base: &str) -> Result<PathBuf, String> {
    let failed = |why: &str| Err(format!("no way from `{base}` to `{path}`: {why}"));
    let (to, from) = (normalize(Path::new(path)), normalize(Path::new(base)));
    if is_rooted(&to) != is_rooted(&from) {
        return failed("only one of them starts at the root");
    }
    let parts = |path: &Path| -> Vec<PathBuf> {
        let parts = path.components().filter(|part| *part != Component::CurDir);
        parts.map(|part| part.as_os_str().into()).collect()
    };
    if to.components().next() != from.components().next()
        && matches!(to.components().next(), Some(Component::Prefix(_)))
    {
        return failed("they are on different drives");
    }
    let (to, from) = (parts(&to), parts(&from));
    let same = to.iter().zip(&from).take_while(|(a, b)| a == b).count();
    if from[same..].iter().any(|part| part.as_os_str() == "..") {
        return failed("the start is above a directory whose name is not known");
    }
    let mut out: PathBuf = from[same..].iter().map(|_| "..").collect();
    out.extend(&to[same..]);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Ok(out)
}

/// Checks that a path would work on every system.
pub fn check_portable(path: &str) -> Result<(), String> {
    for part in Path::new(path).components() {
        let Component::Normal(name) = part else {
            continue;
        };
        let name = name.to_string_lossy();
        let why = if let Some(c) = name.chars().find(|c| "<>:\"|?*\\".contains(*c)) {
            format!("`{c}` is not allowed in names")
        } else if name.chars().any(|c| c < ' ') {
            "control characters are not allowed in names".to_owned()
        } else if name.ends_with(['.', ' ']) {
            "names cannot end with a dot or a space".to_owned()
        } else if is_reserved(&name) {
            "the name is reserved".to_owned()
        } else {
            continue;
        };
        return Err(format!(
            "`{}` does not work on Windows: {why}",
            name.escape_debug()
        ));
    }
    Ok(())
}

fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_lowercase();
    let port = stem.strip_prefix("com").or(stem.strip_prefix("lpt"));
    RESERVED.contains(&stem.as_str())
        || port.is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
}

/// The real place of a path, after following every link.
pub fn canonicalize(path: &str) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    // Windows gives `\\?\C:\dir`, which many programs do not understand.
    let short = real.to_str().and_then(|text| {
        let rest = text.strip_prefix(r"\\?\")?;
        if let Some(share) = rest.strip_prefix(r"UNC\") {
            return Some(PathBuf::from(format!(r"\\{share}")));
        }
        // Longer ones only work in the long form.
        (rest.as_bytes().get(1) == Some(&b':') && rest.len() < 260).then(|| rest.into())
    });
    Ok(short.unwrap_or(real))
}

#[cfg(unix)]
pub fn symlink(target: &str, link: &str) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub fn symlink(target: &str, link: &str) -> io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    // Windows has two kinds. The target is relative to where the link is.
    let near = Path::new(link).parent().unwrap_or(Path::new("."));
    if near.join(target).is_dir() {
        symlink_dir(target, link)
    } else {
        symlink_file(target, link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written with `/`, whatever the system.
    fn text(path: &Path) -> String {
        path.to_str().expect("text").replace('\\', "/")
    }

    fn native(text: &str) -> String {
        text.replace('/', std::path::MAIN_SEPARATOR_STR)
    }

    #[test]
    fn builds() {
        let new = |path| new(path).map(|path| text(&path));
        assert_eq!(new("a//b/./c/"), Ok("a/b/c".to_owned()));
        assert_eq!(new("./run"), Ok("./run".to_owned()));
        assert_eq!(new("/"), Ok("/".to_owned()));
        assert!(new("").is_err() && new("a\0b").is_err());
        let joined = join("a", "b/c.txt").expect("a path");
        assert_eq!(joined.to_str(), Some(native("a/b/c.txt").as_str()));
        assert!(join("a", "/b").is_err() && join("a", "").is_err());
    }

    #[test]
    fn takes_apart() {
        let parent = |path| parent(path).map(text);
        assert_eq!(parent("a/b"), Some("a".to_owned()));
        assert_eq!(parent("a"), Some(".".to_owned()));
        assert_eq!(parent("/a"), Some("/".to_owned()));
        for none in ["/", ".", ".."] {
            assert_eq!(parent(none), None, "{none}");
        }
        assert_eq!(
            with_file_name("a/b.txt", "c").map(|p| text(&p)),
            Ok("a/c".to_owned())
        );
        assert!(with_file_name("a/b", "c/d").is_err() && with_file_name("..", "a").is_err());
        let extension = |new| with_extension("a/b.tar.gz", new).map(|p| text(&p));
        assert_eq!(extension(".xz"), Ok("a/b.tar.xz".to_owned()));
        assert_eq!(extension(""), Ok("a/b.tar".to_owned()));
    }

    #[test]
    fn works_out_dots() {
        let normalize = |path: &str| text(&normalize(Path::new(path)));
        assert_eq!(normalize("a/./b/../c"), "a/c");
        assert_eq!(normalize("../a/.."), "..");
        assert_eq!(normalize("../../a"), "../../a");
        assert_eq!(normalize("a/.."), ".");
        assert_eq!(normalize("/../a"), "/a");
    }

    #[test]
    fn finds_the_way() {
        let way = |to, from| relative_to(to, from).map(|path| text(&path));
        assert_eq!(way("/a/b/c", "/a/x/y"), Ok("../../b/c".to_owned()));
        assert_eq!(way("a/b", "a"), Ok("b".to_owned()));
        assert_eq!(way("a", "."), Ok("a".to_owned()));
        assert_eq!(way("a", "a/."), Ok(".".to_owned()));
        assert_eq!(way("../a", "b"), Ok("../../a".to_owned()));
        assert!(way("/a", "b").is_err() && way("a", "../b").is_err());
    }

    #[test]
    fn knows_what_windows_refuses() {
        for good in ["a/b.txt", "../console", "com10/lpt", ".config/x"] {
            assert_eq!(check_portable(good), Ok(()), "{good}");
        }
        for bad in ["a?b", "aux.txt", "dir/COM1", "end.", "end ", "a\tb"] {
            assert!(check_portable(bad).is_err(), "{bad}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn knows_drives() {
        assert_eq!(new("C:/a/b").expect("a path").to_str(), Some(r"C:\a\b"));
        assert!(join("a", "C:b").is_err() && join("a", r"\b").is_err());
        assert!(relative_to(r"C:\a", r"D:\a").is_err());
        assert_eq!(
            relative_to(r"C:\a\b", r"C:\c").expect("a path").to_str(),
            Some(r"..\a\b")
        );
    }
}
