//! A small full-screen program for trying Ctrl+Z on: it counts, and shows
//! what is typed. `q` quits.

use std::io::{self, Write};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::{cursor, execute, queue, style, terminal};

fn main() -> io::Result<()> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen)?;
    let mut typed = String::new();
    for count in 0u32.. {
        queue!(
            out,
            cursor::MoveTo(3, 2),
            style::Print(format!("count {count}  ")),
            cursor::MoveTo(3, 4),
            style::Print(format!("typed {typed}"))
        )?;
        out.flush()?;
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
        {
            match key.code {
                KeyCode::Char('q') => break,
                KeyCode::Char(c) => typed.push(c),
                _ => {}
            }
        }
    }
    execute!(out, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()
}
