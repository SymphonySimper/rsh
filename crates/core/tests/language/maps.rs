//! Maps and sets, as scripts use them.

use super::{prints, refuses};

#[test]
fn maps() {
    prints(
        r#"
        fn count(words: List<str>) -> HashMap<str, int> {
            let mut found = HashMap::new();
            for word in words { found.insert(word, found.get(word).unwrap_or(0) + 1); }
            found
        }
        let found = count("a b a c".split(" "));
        for key in found.keys().sorted() { print("{key}={found.get(key).unwrap()}"); }
        // The order does not matter, and a copy is a copy.
        print(found == count(["c", "a", "b", "a"]));
        let mut fewer = found;
        print("{fewer.remove("a") == Some(2)} {fewer.remove("a") == None} {fewer.len()} {found.len()}");
        print("{fewer.contains_key("a")} {fewer.is_empty()} {fewer.values()}");
        "#,
        "a=2\nb=1\nc=1\ntrue\ntrue true 2 3\nfalse false [1, 1]",
    );
    prints(
        "let ports = HashMap::from([(\"web\", 80), (\"db\", 1), (\"db\", 5432)]);
        let mut sum = 0; let mut names = [];
        for (name, port) in ports { names.push(name); sum += port; }
        print(\"{names.sorted()} {sum}\");
        for (_name, port) in ports { print(port > 0); break; }",
        "[\"db\", \"web\"] 5512\ntrue",
    );
    // In a loop, a change is for later.
    prints(
        "let mut m = HashMap::from([(1, 1), (2, 2)]);
        for (k, v) in m { m.insert(k + 10, v); m.remove(k); }
        print(m.keys().sorted());",
        "[11, 12]",
    );
}

#[test]
fn maps_inside_of_others() {
    prints(
        r#"
        struct Site { hosts: HashMap<str, List<int>> }
        let mut sites = [Site { hosts: HashMap::new() }];
        sites[0].hosts.insert("a", [1]);
        let mut ports = sites[0].hosts.get("a").unwrap();
        ports.push(2);
        print(sites[0].hosts.insert("a", ports).unwrap());
        print(sites);
        "#,
        "[1]\n[Site { hosts: {\"a\": [1, 2]} }]",
    );
    prints(
        "static PORTS: HashMap<str, int> = HashMap::from([(\"web\", 80)]);
        let names = HashSet::from([1, 2]);
        let task = task::spawn(|| \"{PORTS.get(\"web\").unwrap()} {names.contains(2)}\");
        print(task.wait());",
        "80 true",
    );
}

#[test]
fn sets() {
    prints(
        r#"
        enum Kind { Plain, Size(int) }
        struct Item { name: str, kinds: List<Kind>, at: Option<path> }
        fn item(size: int) -> Item { Item { name: "x", kinds: [Kind::Plain, Kind::Size(size)], at: Some(path("a")) } }
        let mut items = HashSet::from([item(1), item(1), item(2)]);
        print("{items.len()} {items.contains(item(2))} {items.contains(item(3))}");
        print("{items.insert(item(2))} {items.insert(item(3))} {items.remove(item(1))} {items.len()}");
        print(items.to_list().filter(|i| i.kinds == [Kind::Plain, Kind::Size(3)]));
        "#,
        "2 true false\nfalse true true 2\n[Item { name: \"x\", kinds: [Plain, Size(3)], at: \"a\" }]",
    );
    prints(
        "let a = HashSet::from([1, 2, 3]); let b = HashSet::from([3, 4]);
        for all in [a.union(b), a.intersection(b), a.difference(b)] { print(all.to_list().sorted()); }
        let mut sum = 0; for n in a { sum += n; } print(sum);
        let none: HashSet<str> = HashSet::new(); print(\"{none.is_empty()} {none}\");",
        "[1, 2, 3, 4]\n[3]\n[1, 2]\n6\ntrue {}",
    );
}

#[test]
fn mistakes_with_maps() {
    for (src, message) in [
        (
            "let _m = HashMap::from([(1.5, 2)]);",
            "`float` cannot be a key",
        ),
        (
            "struct P { x: float } fn f(_m: HashSet<P>) {}",
            "`float` cannot be a key",
        ),
        (
            "let _m = HashSet::from([HashSet::from([1])]);",
            "`HashSet<int>` cannot be a key",
        ),
        (
            "let mut m = HashMap::new(); m.insert(1, 2); m.insert(\"a\", 2);",
            "expected `int`, found `str`",
        ),
        (
            "let m = HashMap::from([(1, 2)]); m.insert(2, 3);",
            "`m` cannot be changed",
        ),
        (
            "for x in HashMap::from([(1, 2)]) { print(x); }",
            "a map has keys and values",
        ),
        (
            "for (a, b) in [1] { print(a + b); }",
            "`List<int>` has one value at a time, not two",
        ),
        (
            "for (a, _b) in 0..3 { print(a); }",
            "a range has one value at a time, not two",
        ),
        (
            "let _p = (1, 2);",
            "a pair is only for `HashMap::from([...])`",
        ),
        (
            "let _m = HashMap::from([1]);",
            "this is not a key with its value",
        ),
        (
            "let l = [1]; let _m = HashMap::from(l);",
            "`HashMap::from` takes the pairs themselves",
        ),
        (
            "let m = HashMap::from([(\"a\", 1)]); print(m[\"a\"]);",
            "a map has keys, not positions",
        ),
        (
            "let mut m = HashMap::from([(\"a\", 1)]); m[\"a\"] = 2;",
            "a map has keys, not positions",
        ),
        (
            "let _m = HashMap::nwe();",
            "`HashMap` has no function `nwe`",
        ),
        ("fn f(_m: BTreeMap<str, int>) {}", "unknown type `BTreeMap`"),
        (
            "struct HashMap { x: int }",
            "type `HashMap` is already defined",
        ),
        (
            "print(HashMap::from([(1, || 2)]));",
            "`HashMap<int, fn() -> int>` cannot be shown as text",
        ),
    ] {
        refuses(src, &[message]);
    }
    let mistakes = super::mistakes("use std::collections::HashMap; print(1);");
    assert_eq!(mistakes, ["`HashMap` and `HashSet` need no `use`"]);
}
