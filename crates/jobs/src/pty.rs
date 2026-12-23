//! A program running in a virtual terminal of its own.
//!
//! Windows cannot stop a program and hand its terminal to another, which is
//! what Ctrl+Z needs. So no program gets the real terminal: each has its own,
//! and the shell decides which one is shown and typed into.

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtyPair, PtySize, native_pty_system};

use crate::Left;
use crate::keys;
use crate::terminal::{Screen, Shared, Size, lock};

/// How often to check whether the program has ended, while nobody types.
const CHECK: Duration = Duration::from_millis(10);
/// How long to wait for the last output of a program that has ended.
const DRAIN: Duration = Duration::from_millis(500);

type Input = Arc<Mutex<Box<dyn Write + Send>>>;

/// A terminal made ahead of time. Windows starts a program for each one, which
/// can take a while, so the shell does this while it waits for a command.
pub struct Spare {
    pair: PtyPair,
    size: Size,
}

impl Spare {
    pub fn new() -> Result<Self, String> {
        let size = Size::current();
        let pair = native_pty_system().openpty(pty_size(size));
        pair.map(|pair| Self { pair, size })
            .map_err(|e| e.to_string())
    }
}

pub struct Job {
    child: Box<dyn Child + Send + Sync>,
    screen: Shared,
    input: Input,
    size: Size,
    // Closing these ends the output, so they go before waiting for it.
    master: Option<Box<dyn MasterPty + Send>>,
    reader: Option<JoinHandle<()>>,
}

impl Job {
    pub fn start(
        spare: Spare,
        program: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<Self, Box<dyn Error>> {
        let Spare { pair, size: old } = spare;
        let size = Size::current();
        if size != old {
            // Only cosmetic if it fails: the program sees the old size.
            let _ = pair.master.resize(pty_size(size));
        }
        let (col, row) = crossterm::cursor::position().unwrap_or((0, 0));
        let path = if program.contains(std::path::is_separator) {
            std::path::absolute(program)?.into()
        } else {
            OsString::from(program)
        };
        let mut command = CommandBuilder::new(path);
        command.args(args);
        command.cwd(std::env::current_dir()?);
        for (name, value) in env {
            command.env(name, value);
        }

        let screen: Shared = Arc::new(Mutex::new(Screen::new(size, (row, col))));
        let input: Input = Arc::new(Mutex::new(pair.master.take_writer()?));
        let output = pair.master.try_clone_reader()?;
        // Read before starting: Windows asks for the cursor position first,
        // and waits for the answer.
        let reader = {
            let (screen, input) = (Arc::clone(&screen), Arc::clone(&input));
            std::thread::spawn(move || read_output(output, &screen, &input))
        };
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|_| format!("cannot run `{program}`"))?;
        Ok(Self {
            child,
            screen,
            input,
            size,
            master: Some(pair.master),
            reader: Some(reader),
        })
    }

    /// Shows the program again, exactly as it looks now.
    pub fn resume(&mut self) -> io::Result<()> {
        self.fit(Size::current());
        lock(&self.screen).attach()
    }

    /// Gives the keyboard to the program until it ends or is suspended.
    pub fn foreground(&mut self) -> io::Result<Left> {
        crossterm::terminal::enable_raw_mode()?;
        let result = self.pass_keys();
        crossterm::terminal::disable_raw_mode()?;
        lock(&self.screen).detach()?;
        result
    }

    fn pass_keys(&mut self) -> io::Result<Left> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.drain();
                return Ok(Left::Ended(status.exit_code() as i32));
            }
            if !event::poll(CHECK)? {
                continue;
            }
            let bytes = match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Release => continue,
                Event::Key(key)
                    if key.code == KeyCode::Char('z') && key.modifiers == KeyModifiers::CONTROL =>
                {
                    return Ok(Left::Suspended);
                }
                Event::Key(key) => keys::encode(key, lock(&self.screen).application_cursor()),
                Event::Paste(text) if lock(&self.screen).bracketed_paste() => {
                    format!("\x1b[200~{text}\x1b[201~").into_bytes()
                }
                Event::Paste(text) => text.into_bytes(),
                Event::Resize(cols, rows) => {
                    self.fit(Size { rows, cols });
                    continue;
                }
                _ => continue,
            };
            // The program may have just ended, which the next check notices.
            let _ = send(&self.input, &bytes);
        }
    }

    fn fit(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        lock(&self.screen).resize(size);
        if let Some(master) = &self.master {
            // Only cosmetic if it fails: the program keeps its old size.
            let _ = master.resize(pty_size(size));
        }
    }

    /// The exit status, if the program ended while in the background.
    pub fn ended(&mut self) -> Option<i32> {
        let status = self.child.try_wait().ok()??;
        Some(status.exit_code() as i32)
    }

    /// Waits for output that was still on its way when the program ended.
    fn drain(&mut self) {
        drop(self.master.take());
        let Some(reader) = self.reader.take() else {
            return;
        };
        let start = Instant::now();
        // Something the program left running can keep the output open.
        while !reader.is_finished() && start.elapsed() < DRAIN {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // Does nothing if it has already ended.
        let _ = self.child.kill();
    }
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn send(input: &Input, bytes: &[u8]) -> io::Result<()> {
    let mut input = input
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    input.write_all(bytes)?;
    input.flush()
}

fn read_output(mut output: Box<dyn Read + Send>, screen: &Shared, input: &Input) {
    let mut buffer = [0; 8192];
    // An error means the program closed its terminal, like an end does.
    while let Ok(len @ 1..) = output.read(&mut buffer) {
        let reply = lock(screen).output(&buffer[..len]);
        match reply {
            Ok(reply) if !reply.is_empty() => {
                let _ = send(input, &reply);
            }
            _ => {}
        }
    }
}
