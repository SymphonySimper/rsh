//! A prototype of job control that also works on Windows: Ctrl+Z, `jobs`
//! and `fg`. It will become part of the interactive shell.

mod job;
mod keys;
mod terminal;

use std::io::{self, Write};

use job::{Job, Left};

const HELP: &str = "\
Type a program to run it. Press Ctrl+Z to put it in the background.
  jobs      list programs in the background
  fg [n]    bring one back
  cd <dir>  change directory
  exit      leave, and stop what is in the background";

#[derive(Default)]
struct Shell {
    jobs: Vec<(usize, Job)>,
}

fn main() -> io::Result<()> {
    // Older Windows consoles print escape codes as text until told not to.
    #[cfg(windows)]
    if !crossterm::ansi_support::supports_ansi() {
        return Err(io::Error::other(
            "this terminal is too old: it needs Windows 10 or later",
        ));
    }
    println!("rsh job control prototype\n{HELP}\n");
    let mut shell = Shell::default();
    loop {
        shell.report_ended();
        print!("rsh> ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Ok(());
        }
        let words = split(&line);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let result = match words.as_slice() {
            [] => Ok(()),
            ["exit"] => return Ok(()),
            ["help"] => {
                println!("{HELP}");
                Ok(())
            }
            ["jobs"] => {
                for (id, job) in &shell.jobs {
                    println!("[{id}] {}", job.name);
                }
                Ok(())
            }
            ["fg", which @ ..] => shell.bring_back(which.first().copied()),
            ["cd", dir] => std::env::set_current_dir(dir),
            _ => shell.start(&split(&line)),
        };
        if let Err(e) = result {
            println!("error: {e}");
        }
    }
}

impl Shell {
    fn start(&mut self, words: &[String]) -> io::Result<()> {
        let job = Job::start(words).map_err(|e| io::Error::other(e.to_string()))?;
        let id = self.jobs.iter().map(|(id, _)| id + 1).max().unwrap_or(1);
        self.watch(id, job)
    }

    fn bring_back(&mut self, which: Option<&str>) -> io::Result<()> {
        let at = match which {
            Some(id) => self.jobs.iter().position(|(n, _)| n.to_string() == id),
            None => self.jobs.len().checked_sub(1),
        };
        let Some(at) = at else {
            return Err(io::Error::other("there is no such job"));
        };
        let (id, mut job) = self.jobs.remove(at);
        job.resume()?;
        self.watch(id, job)
    }

    fn watch(&mut self, id: usize, mut job: Job) -> io::Result<()> {
        match job.foreground()? {
            Left::Suspended => {
                println!("\n[{id}] in the background: {}", job.name);
                self.jobs.push((id, job));
            }
            Left::Ended(0) => {}
            Left::Ended(status) => println!("`{}` failed with status {status}", job.name),
        }
        Ok(())
    }

    fn report_ended(&mut self) {
        self.jobs.retain_mut(|(id, job)| match job.ended() {
            Some(status) => {
                println!("[{id}] ended with status {status}: {}", job.name);
                false
            }
            None => true,
        });
    }
}

/// Splits a line into words. Double quotes keep spaces together.
fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.trim().chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        words.push(word);
    }
    words
}
