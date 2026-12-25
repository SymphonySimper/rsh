//! Checks that the site colours the words that the language has.

#![expect(clippy::disallowed_methods, reason = "nobody waits for a test")]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rsh_core::KEYWORDS;
use rsh_core::reference::groups;

/// The words that `rsh.js` lists as one kind.
fn words<'a>(script: &'a str, kind: &str) -> BTreeSet<&'a str> {
    let (_, list) = script.split_once(&format!("{kind}:")).expect("the kind");
    let list = list.split('"').nth(1).expect("its words");
    list.split(' ').collect()
}

#[test]
fn knows_the_language() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/rsh.js");
    let script = fs::read_to_string(path).expect("the highlighter");

    let mut keywords = words(&script, "keyword");
    // `true` and `false` have the colour of values, as `None` does.
    let literals = words(&script, "literal").into_iter();
    keywords.extend(literals.filter(|word| KEYWORDS.contains(word)));
    assert_eq!(
        keywords,
        BTreeSet::from(KEYWORDS),
        "keywords in docs/rsh.js"
    );

    let types = words(&script, "type");
    let owners = groups().filter(|group| !group.is_module() && !group.owner.is_empty());
    // Nobody can write the name of what `shell::set_prompt` passes.
    let owners = owners
        .map(|group| group.owner)
        .filter(|name| *name != "Prompt");
    let missing: Vec<&str> = owners.filter(|name| !types.contains(name)).collect();
    assert!(
        missing.is_empty(),
        "add these types to docs/rsh.js: {missing:?}"
    );
}
