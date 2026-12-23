//! Running programs in the foreground and background.
//!
//! Unix has job control built in, which `native` uses: Ctrl+Z pauses a
//! program. Windows has none, so `pty` gives each program a terminal of its
//! own, and Ctrl+Z only looks away: the program keeps running.

mod keys;
#[cfg(unix)]
pub mod native;
pub mod pty;
mod terminal;

/// Why a program is no longer in the foreground.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    /// Ctrl+Z.
    Suspended,
    /// The exit status.
    Ended(i32),
}
