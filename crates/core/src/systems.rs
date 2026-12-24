//! The systems that a script can run on.

/// What `target_os` can be.
pub const NAMES: [&str; 3] = ["linux", "macos", "windows"];

/// Some of the systems, with a bit for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Systems(u8);

impl Default for Systems {
    fn default() -> Self {
        Self::ALL
    }
}

impl Systems {
    pub const ALL: Self = Self((1 << NAMES.len()) - 1);
    pub const NONE: Self = Self(0);

    pub fn named(name: &str) -> Option<Self> {
        let at = NAMES.iter().position(|known| *known == name)?;
        Some(Self(1 << at))
    }

    /// The one that this runs on. Any other, such as a BSD, is most like Linux.
    pub fn here() -> Self {
        Self::named(std::env::consts::OS).unwrap_or(Self(1))
    }

    pub fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn is_empty(self) -> bool {
        self == Self::NONE
    }

    pub fn is_here(self) -> bool {
        !self.and(Self::here()).is_empty()
    }

    pub fn names(self) -> Vec<&'static str> {
        let names = NAMES.iter().enumerate();
        let names = names.filter(|(at, _)| self.0 & (1 << at) != 0);
        names.map(|(_, name)| *name).collect()
    }
}
