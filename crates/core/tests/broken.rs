//! Feeds damaged scripts to the checker, which must report them, not crash.

use rsh_core::check;

/// A small random number generator, so that failures can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

#[test]
fn damaged_scripts_do_not_crash_the_checker() {
    let src = include_str!("../../../examples/tour.rsh");
    assert!(check(src).is_ok());
    let chars: Vec<char> = src.chars().collect();
    let words: Vec<&str> = src
        .split_inclusive([' ', '(', ')', '.', ';', '\n'])
        .collect();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for round in 0..20_000 {
        let damaged: String = if round % 2 == 0 {
            let mut chars = chars.clone();
            for _ in 0..=random.below(4) {
                let at = random.below(chars.len());
                match random.below(3) {
                    0 => drop(chars.remove(at)),
                    1 => chars[at] = chars[random.below(chars.len())],
                    _ => chars.truncate(at.max(10)),
                }
            }
            chars.into_iter().collect()
        } else {
            let mut words = words.clone();
            for _ in 0..=random.below(4) {
                let (a, b) = (random.below(words.len()), random.below(words.len()));
                if random.below(2) == 0 {
                    words.swap(a, b);
                } else {
                    words[a] = words[b];
                }
            }
            words.concat()
        };
        if let Err(diags) = check(&damaged) {
            assert!(!diags.is_empty());
            for diag in diags {
                diag.render("damaged", &damaged);
            }
        }
    }
}
