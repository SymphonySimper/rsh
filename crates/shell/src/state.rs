//! What the shell remembers besides the language's variables, and how it runs
//! commands.

use std::collections::BTreeMap;
use std::io::{self, PipeReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

#[cfg(unix)]
use rsh_jobs::native;
use rsh_jobs::{Left, pty};

use rsh_core::{Failed, Host, Redirect, Step, find_program, reference};

use crate::commands::{COMMANDS, FILES, KEYS};
use crate::dirs::{Dirs, matching};
use crate::files::{self, Args, Io};
use crate::finder;
use crate::history;
use crate::later::Later;
use crate::man;

enum Kind {
    #[cfg(unix)]
    Native(native::Job),
    /// For Windows, which cannot pause programs.
    Pty(Box<pty::Job>),
}

struct Job {
    id: usize,
    name: String,
    kind: Kind,
    paused: bool,
    /// The shell's own commands in the same pipe.
    helpers: Vec<Helper>,
}

type Input = Option<Box<dyn Read + Send>>;
type Output = Option<Box<dyn Write + Send>>;
type Helper = JoinHandle<Result<(), Failed>>;

pub struct State {
    pub data: PathBuf,
    pub dirs: Dirs,
    pub later: Later,
    /// Set by Ctrl+C.
    pub interrupt: Arc<AtomicBool>,
    /// The status to leave with.
    pub exit: Option<i32>,
    /// The last failure has been shown, or needs no message.
    pub quiet: bool,
    previous: Option<PathBuf>,
    jobs: Vec<Job>,
    warned: bool,
    /// The status of the last line.
    pub last: i32,
    /// Give each program a terminal of its own.
    use_pty: bool,
    spare: Option<JoinHandle<Result<pty::Spare, String>>>,
}

/// One part of a pipe.
enum Part {
    Text(String),
    /// Choose from the input, starting with these words.
    Pick(String),
    Files(String, Vec<String>),
    Program(Command),
}

impl State {
    pub fn new(data: PathBuf, interrupt: Arc<AtomicBool>) -> Self {
        Self {
            dirs: Dirs::new(&data),
            later: Later::default(),
            data,
            interrupt,
            exit: None,
            quiet: false,
            previous: None,
            jobs: Vec::new(),
            warned: false,
            last: 0,
            // Elsewhere only to try it out.
            use_pty: cfg!(windows) || std::env::var_os("RSH_PTY").is_some(),
            spare: None,
        }
    }

    pub fn options_dir(&self) -> PathBuf {
        self.data.join("options")
    }

    pub fn interrupted(&self) -> bool {
        self.interrupt.load(Ordering::Relaxed)
    }

    pub fn job_ids(&self) -> impl Iterator<Item = (String, String)> {
        let jobs = self.jobs.iter();
        jobs.map(|job| (job.id.to_string(), job.name.clone()))
    }

    /// Gets ready while the user types: making a terminal can be slow.
    pub fn prepare(&mut self) {
        if self.use_pty && self.spare.is_none() {
            self.spare = Some(std::thread::spawn(pty::Spare::new));
        }
    }

    pub fn report_ended(&mut self) {
        self.jobs.retain_mut(|job| {
            let ended = match &mut job.kind {
                #[cfg(unix)]
                Kind::Native(native) => native.ended(),
                Kind::Pty(pty) => pty.ended(),
            };
            match ended {
                Some(0) => println!("[{}] done: {}", job.id, job.name),
                Some(status) => println!("[{}] ended with status {status}: {}", job.id, job.name),
                None => {}
            }
            ended.is_none()
        });
    }

    /// The directories so far, with those still being saved.
    pub fn known_dirs(&self) -> io::Result<Vec<String>> {
        self.later.finish();
        self.dirs.load()
    }

    /// Remembers where the shell is, if the last line moved it.
    pub fn moved(&mut self, before: Option<PathBuf>) {
        let now = std::env::current_dir().ok();
        if let (Some(now), true) = (&now, now != before) {
            let (dirs, now) = (self.dirs.clone(), now.clone());
            self.later.run(move || {
                // Not worth a message each time if the file cannot be written.
                let _ = dirs.add(&now);
                Ok(())
            });
            self.previous = before;
        }
    }

    fn own(
        &mut self,
        name: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<(), Failed> {
        let bad = |message: String| Err((message, 2));
        let first = args.first().map(String::as_str);
        match name {
            "cd" => {
                let dir = match (first, args.len()) {
                    (None, _) => {
                        std::env::home_dir().ok_or(("there is no home directory".to_owned(), 1))?
                    }
                    (Some("-"), 1) => match self.previous.clone() {
                        Some(dir) => dir,
                        None => return bad("there is no directory to go back to".to_owned()),
                    },
                    (Some(dir), 1) => dir.into(),
                    _ => {
                        return bad("`cd` takes one directory: quote a name with spaces".to_owned());
                    }
                };
                go(dir)
            }
            "z" => {
                let Some(first) = first else {
                    return self.own("cd", args, env);
                };
                // What `cd` has just added may still be on its way to the file.
                self.later.finish();
                if args.len() == 1 && (first == "-" || std::path::Path::new(first).is_dir()) {
                    let before = std::env::current_dir().ok();
                    self.own("cd", args, env)?;
                    // Going somewhere else remembers it, but `z .` does not.
                    let here = std::env::current_dir().ok();
                    return match here.filter(|here| Some(here) == before.as_ref()) {
                        Some(here) => self.dirs.add(&here).map_err(dirs_failed),
                        None => Ok(()),
                    };
                }
                if matches!(first, "-d" | "--delete") {
                    return self.forget(&args[1..]);
                }
                if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
                    return bad(format!(
                        "`z` does not know the option `{option}`: `z --help` shows those it has"
                    ));
                }
                let found = matching(self.dirs.load().map_err(dirs_failed)?, args);
                // Those on a drive that is not there now may come back.
                match found
                    .into_iter()
                    .find(|dir| std::path::Path::new(dir).is_dir())
                {
                    Some(dir) => {
                        println!("{dir}");
                        go(dir.into())
                    }
                    None => Err((format!("no directory matches `{}`", args.join(" ")), 1)),
                }
            }
            "fg" | "bg" => {
                let id = first.map(|id| id.trim_start_matches('%'));
                let at = match id {
                    Some(id) => self.jobs.iter().position(|job| job.id.to_string() == id),
                    None => self.jobs.len().checked_sub(1),
                };
                let Some(at) = at else {
                    return Err(("there is no such job".to_owned(), 1));
                };
                if name == "bg" {
                    return self.background(at);
                }
                let mut job = self.jobs.remove(at);
                println!("{}", job.name);
                let resumed = match &mut job.kind {
                    #[cfg(unix)]
                    Kind::Native(native) => native.resume(),
                    Kind::Pty(pty) => pty.resume(),
                };
                resumed.map_err(|e| (format!("cannot continue it: {e}"), 1))?;
                self.watch(job)
            }
            "learn" => self.learn(args, env),
            "exit" => {
                let status = match first.map(str::parse) {
                    None => 0,
                    Some(Ok(status)) => status,
                    Some(Err(_)) => return bad("the status must be a number".to_owned()),
                };
                if !self.jobs.is_empty() && !std::mem::replace(&mut self.warned, true) {
                    let message = "programs are still in the background: `exit` again to stop them";
                    return Err((message.to_owned(), 1));
                }
                self.exit = Some(status);
                Ok(())
            }
            _ => Err((format!("`{name}` is not a command"), 127)),
        }
    }

    /// Takes a directory off the list of `z`, asking which one unless it is
    /// written out.
    fn forget(&self, words: &[String]) -> Result<(), Failed> {
        let dirs = self.dirs.load().map_err(dirs_failed)?;
        let path = match words {
            [path] if dirs.contains(path) => path.clone(),
            _ => {
                if dirs.is_empty() {
                    return Err(("`z` does not know any directories yet".to_owned(), 1));
                }
                // With those that are gone, which `z --list` leaves out.
                let items = finder::from_list(matching(dirs, &[]));
                choose("Forget a directory", items, &words.join(" "))?
                    .ok_or((String::new(), 130))?
            }
        };
        self.dirs.remove(&path).map_err(dirs_failed)?;
        println!("forgot {path}");
        Ok(())
    }

    fn background(&mut self, at: usize) -> Result<(), Failed> {
        let job = &mut self.jobs[at];
        #[cfg(unix)]
        if let Kind::Native(native) = &job.kind {
            let result = native.background();
            result.map_err(|e| (format!("cannot continue it: {e}"), 1))?;
        }
        job.paused = false;
        println!("[{}] running: {}", job.id, job.name);
        Ok(())
    }

    fn learn(&mut self, args: &[String], env: &BTreeMap<String, String>) -> Result<(), Failed> {
        let Some((program, rest)) = args.split_first() else {
            return Err(("usage: learn <program> [command]".to_owned(), 2));
        };
        let path = resolve(program, env)?;
        let output = Command::new(path)
            .args(rest)
            .arg("--help")
            .envs(env)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| files::fail("run", program, &e))?;
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text += &String::from_utf8_lossy(&output.stderr);
        let name = page_name(args);
        let learned = man::learn(&name, &text, &self.options_dir());
        match learned.map_err(|e| files::fail("write", &name, &e))? {
            (0, 0) => Err((
                format!("found no options in `{} --help`", args.join(" ")),
                1,
            )),
            (options, commands) => {
                println!("learned {options} options and {commands} commands");
                Ok(())
            }
        }
    }

    /// The output of commands that only show something.
    fn text(
        &self,
        name: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Option<Result<String, Failed>> {
        let mut out = String::new();
        if let [only] = args
            && matches!(only.as_str(), "--help" | "-h")
        {
            return about_command(name).map(Ok);
        }
        match name {
            "z" if matches!(args.first().map(String::as_str), Some("-l" | "--list")) => {
                let dirs = match self.known_dirs() {
                    Ok(dirs) => dirs,
                    Err(e) => return Some(Err(dirs_failed(e))),
                };
                for dir in matching(dirs, &args[1..]) {
                    // Only paths, so that `z -l | pick` works. Whether they are
                    // still there is not checked, as a slow drive takes long.
                    out += &format!("{dir}\n");
                }
                if out.is_empty() {
                    let why = "no directory matches: `cd` adds those you go to";
                    return Some(Err((why.to_owned(), 1)));
                }
            }
            "status" => out = format!("{}\n", self.last),
            "jobs" => {
                for job in &self.jobs {
                    let state = if job.paused { "paused " } else { "running" };
                    out += &format!("[{}] {state} {}\n", job.id, job.name);
                }
            }
            "history" => {
                let details = match args {
                    [] => false,
                    [only] if matches!(only.as_str(), "-l" | "--list") => true,
                    _ => return Some(Err(("usage: history [-l]".to_owned(), 2))),
                };
                self.later.finish();
                let shown = history::show(&self.data, details);
                return Some(shown.map_err(|e| files::fail("read", "the history", &e)));
            }
            "which" => {
                for arg in args {
                    let own = COMMANDS
                        .iter()
                        .map(|c| c.0)
                        .chain(FILES.iter().map(|c| c.0));
                    if own.into_iter().any(|name| name == arg) {
                        out += &format!("{arg}: built in\n");
                        continue;
                    }
                    match resolve(arg, env) {
                        Ok(path) => out += &format!("{}\n", path.display()),
                        Err(e) => return Some(Err(e)),
                    }
                }
            }
            "help" if args.is_empty() => out += &help(),
            "help" => return Some(help_about(args)),
            _ => return None,
        }
        Some(Ok(out))
    }

    fn part(
        &self,
        step: &Step,
        alone: bool,
        first: bool,
        env: &BTreeMap<String, String>,
    ) -> Result<Part, Failed> {
        let name = step.program.as_str();
        let from_file = step
            .redirects
            .iter()
            .any(|(kind, _)| *kind == Redirect::Read);
        let has_input = !first || from_file;
        if let Some(text) = self.text(name, &step.args, env) {
            return text.map(Part::Text);
        }
        if name == "pick" {
            return Ok(Part::Pick(step.args.join(" ")));
        }
        if COMMANDS.iter().any(|(own, ..)| *own == name) {
            let why = if alone {
                "cannot be redirected"
            } else {
                "does not work in a pipe"
            };
            return Err((format!("`{name}` {why}"), 2));
        }
        let unknown = match files::parse(name, &step.args) {
            Some(Ok(_)) if files::may_block(name, &step.args, has_input) => {
                Some(("which file? Give at least one path".to_owned(), 2))
            }
            Some(Ok(_)) => return Ok(Part::Files(step.program.clone(), step.args.clone())),
            // Perhaps the program of the same name knows the option.
            Some(Err(message)) => Some((message, 2)),
            None => None,
        };
        let path = resolve(name, env).map_err(|missing| unknown.unwrap_or(missing))?;
        let mut step = step.clone();
        if cfg!(windows) {
            // Finds `npm.cmd` for `npm`, which Windows itself does not.
            step.program = path.display().to_string();
        }
        step.command(env).map(Part::Program)
    }

    fn watch(&mut self, mut job: Job) -> Result<(), Failed> {
        let left = match &mut job.kind {
            #[cfg(unix)]
            Kind::Native(native) => native.foreground(),
            Kind::Pty(pty) => pty.foreground(),
        };
        match left.map_err(|e| (format!("lost `{}`: {e}", job.name), 1))? {
            Left::Suspended => {
                job.paused = !matches!(job.kind, Kind::Pty(_));
                let state = if job.paused {
                    "paused"
                } else {
                    "in the background"
                };
                println!(
                    "\n[{}] {state}: {}  (`fg` brings it back)",
                    job.id, job.name
                );
                self.jobs.push(job);
                self.quiet = true;
                // What bash gives, so that `a && b` does not go on.
                Err((String::new(), 148))
            }
            Left::Ended(status) => {
                let helped = finish(job.helpers);
                if status != 0 {
                    self.quiet = true;
                    if status == 130 {
                        println!();
                    }
                    return Err((
                        format!("`{}` failed with status {status}", job.name),
                        status,
                    ));
                }
                helped
            }
        }
    }

    fn start_pty(
        &mut self,
        step: &Step,
        name: String,
        env: &BTreeMap<String, String>,
    ) -> Result<(), Failed> {
        let path = resolve(&step.program, env)?;
        let spare = match self.spare.take() {
            Some(spare) => spare.join().unwrap_or_else(|_| pty::Spare::new()),
            None => pty::Spare::new(),
        };
        let failed = |e: String| (format!("cannot run `{}`: {e}", step.program), 126);
        let spare = spare.map_err(failed)?;
        let path = path.display().to_string();
        let job =
            pty::Job::start(spare, &path, &step.args, env).map_err(|e| failed(e.to_string()))?;
        self.watch(Job {
            id: self.next_id(),
            name,
            kind: Kind::Pty(Box::new(job)),
            paused: false,
            helpers: Vec::new(),
        })
    }

    fn next_id(&self) -> usize {
        self.jobs.iter().map(|job| job.id + 1).max().unwrap_or(1)
    }
}

impl Host for State {
    fn run(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
        capture: bool,
    ) -> Result<String, Failed> {
        let done = |()| String::new();
        self.quiet = false;
        if let ([step], false) = (steps, capture)
            && step.redirects.is_empty()
        {
            let own = COMMANDS.iter().any(|(name, ..)| *name == step.program);
            if own && step.program != "pick" && self.text(&step.program, &step.args, env).is_none()
            {
                return self.own(&step.program, &step.args, env).map(done);
            }
        }
        let name: Vec<String> = steps
            .iter()
            .map(|s| [vec![s.program.clone()], s.args.clone()].concat().join(" "))
            .collect();
        let name = name.join(" | ");

        // Find every program before starting any.
        let alone = steps.len() == 1;
        let parts = steps.iter().enumerate();
        let parts = parts.map(|(i, step)| self.part(step, alone, i == 0, env));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        if capture && parts.iter().all(|part| matches!(part, Part::Program(_))) {
            return rsh_core::run_steps(steps, true, env, true);
        }
        if let ([step], [Part::Program(command)]) = (steps, parts.as_slice())
            && self.use_pty
            && step.redirects.is_empty()
            && safe_for_pty(command, &step.args)
        {
            return self.start_pty(step, name, env).map(done);
        }

        // Choosing needs the keyboard, which job control gives away.
        let picks = parts.iter().any(|part| matches!(part, Part::Pick(_)));
        let mut output = None;
        let mut commands = Vec::new();
        let mut helpers: Vec<(Part, Input, Output)> = Vec::new();
        let mut input: Option<PipeReader> = None;
        let pipe = || io::pipe().map_err(|e| (format!("cannot make a pipe: {e}"), 1));
        for (i, (step, part)) in steps.iter().zip(parts).enumerate() {
            let from_file = step
                .redirects
                .iter()
                .any(|(kind, _)| *kind == Redirect::Read);
            let to_file = step
                .redirects
                .iter()
                .any(|(kind, _)| *kind != Redirect::Read);
            let from = input.take().filter(|_| !from_file);
            let mut to = None;
            if i + 1 < steps.len() {
                let (reader, writer) = pipe()?;
                input = Some(reader);
                // With output in a file, the next one gets an empty pipe.
                to = (!to_file).then_some(writer);
            } else if capture && !to_file {
                let (reader, writer) = pipe()?;
                output = Some(reader);
                to = Some(writer);
            }
            if let Part::Program(mut command) = part {
                if let Some(from) = from {
                    command.stdin(from);
                }
                if let Some(to) = to {
                    command.stdout(to);
                }
                commands.push(command);
                continue;
            }
            let mut from = from.map(|from| Box::new(from) as Box<dyn Read + Send>);
            let mut to = to.map(|to| Box::new(to) as Box<dyn Write + Send>);
            for (kind, path) in &step.redirects {
                let file = rsh_core::open(*kind, path)?;
                match kind {
                    Redirect::Read => from = Some(Box::new(file)),
                    _ => to = Some(Box::new(file)),
                }
            }
            helpers.push((part, from, to));
        }

        if commands.is_empty() && helpers.len() == 1 && !capture {
            let results = helpers
                .into_iter()
                .map(|(part, from, to)| help_with(part, from, to, &self.interrupt));
            return self.settle(results.collect()).map(done);
        }
        let helpers: Vec<Helper> = helpers
            .into_iter()
            .map(|(part, from, to)| {
                let interrupt = Arc::clone(&self.interrupt);
                std::thread::spawn(move || help_with(part, from, to, &interrupt))
            })
            .collect();
        #[cfg(unix)]
        if !commands.is_empty() && !capture && !picks {
            return self.start(commands, name, helpers).map(done);
        }
        let _ = picks;
        let result = run_plain(commands, helpers, output);
        self.quiet = matches!(&result, Err((message, _)) if message.is_empty());
        result
    }
}

impl State {
    /// An empty message means that the status says it all.
    fn settle(&mut self, result: Result<(), Failed>) -> Result<(), Failed> {
        self.quiet = matches!(&result, Err((message, _)) if message.is_empty());
        result
    }

    #[cfg(unix)]
    fn start(
        &mut self,
        commands: Vec<Command>,
        name: String,
        helpers: Vec<Helper>,
    ) -> Result<(), Failed> {
        let programs: Vec<String> = commands
            .iter()
            .map(|c| c.get_program().to_string_lossy().into_owned())
            .collect();
        let job = native::Job::start(commands).map_err(|(i, e)| {
            (
                format!("cannot run `{}`: {}", programs[i], rsh_core::reason(&e)),
                126,
            )
        })?;
        self.watch(Job {
            id: self.next_id(),
            name,
            kind: Kind::Native(job),
            paused: false,
            helpers,
        })
    }
}

/// Runs programs without job control, and returns the output if there is a
/// pipe to read it from.
fn run_plain(
    commands: Vec<Command>,
    helpers: Vec<Helper>,
    output: Option<PipeReader>,
) -> Result<String, Failed> {
    let mut children = Vec::new();
    let mut failed = Ok(());
    for mut command in commands {
        let name = command.get_program().to_string_lossy().into_owned();
        match command.spawn() {
            Ok(child) => children.push((name, child)),
            Err(e) => {
                let message = format!("cannot run `{name}`: {}", rsh_core::reason(&e));
                failed = Err((message, 126));
                break;
            }
        }
    }
    let mut bytes = Vec::new();
    if let Some(mut output) = output {
        let read = output.read_to_end(&mut bytes);
        read.map_err(|e| (format!("cannot read output: {e}"), 1))?;
    }
    for (name, mut child) in children {
        let status = child.wait().map_or(1, status_of);
        if status != 0 && failed.is_ok() {
            failed = Err((format!("`{name}` failed with status {status}"), status));
        }
    }
    finish(helpers).and(failed)?;
    let mut text =
        String::from_utf8(bytes).map_err(|_| ("the output is not valid text".to_owned(), 1))?;
    text.truncate(text.trim_end_matches(['\n', '\r']).len());
    Ok(text)
}

#[cfg(unix)]
fn status_of(status: ExitStatus) -> i32 {
    const SIGPIPE: i32 = 13;
    match std::os::unix::process::ExitStatusExt::signal(&status) {
        // What it wrote to had seen enough.
        Some(SIGPIPE) => 0,
        Some(signal) => 128 + signal,
        None => status.code().unwrap_or(1),
    }
}

#[cfg(not(unix))]
fn status_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

/// Runs one of the shell's own commands.
fn help_with(part: Part, input: Input, out: Output, interrupt: &AtomicBool) -> Result<(), Failed> {
    let terminal = out.is_none() && io::IsTerminal::is_terminal(&io::stdout());
    let out = out.unwrap_or_else(|| Box::new(io::stdout()));
    let mut io = Io {
        input,
        out: Box::new(io::BufWriter::with_capacity(1 << 16, out)),
        terminal,
        interrupt,
    };
    match part {
        Part::Pick(words) => {
            let (title, items) = match io.input.take() {
                Some(input) => ("Pick", finder::lines(input)),
                None => ("Files", finder::files(false)),
            };
            match choose(title, items, &words)? {
                Some(line) => {
                    let written = writeln!(io.out, "{line}").and_then(|()| io.out.flush());
                    written.map_err(files::output)
                }
                None => Err((String::new(), 130)),
            }
        }
        // A program after it that stops reading early is fine.
        Part::Text(text) => {
            let written = io
                .out
                .write_all(text.as_bytes())
                .and_then(|()| io.out.flush());
            match written {
                Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(files::output(e)),
                _ => Ok(()),
            }
        }
        Part::Files(name, args) => {
            let args: Args = match files::parse(&name, &args) {
                Some(Ok(args)) => args,
                Some(Err(message)) => return Err((message, 2)),
                None => return Err((format!("`{name}` is not a command"), 127)),
            };
            files::run(&name, &args, &mut io)
        }
        Part::Program(_) => Ok(()),
    }
}

fn finish(helpers: Vec<Helper>) -> Result<(), Failed> {
    let mut result = Ok(());
    for helper in helpers {
        let stopped = Err(("a command stopped unexpectedly".to_owned(), 1));
        result = result.and(helper.join().unwrap_or(stopped));
    }
    result
}

fn go(dir: PathBuf) -> Result<(), Failed> {
    std::env::set_current_dir(&dir).map_err(|e| files::fail("go to", &dir, &e))
}

fn resolve(name: &str, env: &BTreeMap<String, String>) -> Result<PathBuf, Failed> {
    let path = env.get("PATH").map(String::as_str);
    find_program(name, path).ok_or_else(|| (format!("program `{name}` not found"), 127))
}

/// `git commit` is described in `git-commit`.
pub fn page_name(words: &[String]) -> String {
    let names = words.iter().filter(|word| !word.starts_with('-'));
    let names: Vec<&str> = names
        .map(|word| word.rsplit(['/', '\\']).next().unwrap_or(word))
        .map(|word| word.trim_end_matches(".exe"))
        .collect();
    names.join("-")
}

/// Windows runs `.cmd` and `.bat` files through `cmd`, which gives some
/// characters a meaning. The standard library escapes those correctly, but
/// the virtual terminal does not, so without them only.
fn safe_for_pty(command: &Command, args: &[String]) -> bool {
    let program = command.get_program().to_string_lossy().to_lowercase();
    if !program.ends_with(".cmd") && !program.ends_with(".bat") {
        return true;
    }
    let safe = |c: char| c.is_alphanumeric() || "-_./\\:=@+,".contains(c);
    args.iter()
        .all(|arg| !arg.is_empty() && arg.chars().all(safe))
}

fn dirs_failed(e: io::Error) -> Failed {
    files::fail("open", "the list of directories", &e)
}

fn choose(
    title: &'static str,
    items: finder::Items,
    query: &str,
) -> Result<Option<String>, Failed> {
    let chosen = finder::choose(title, items, query);
    chosen.map_err(|e| (format!("cannot use the terminal: {e}"), 1))
}

/// How to use one of the shell's own commands.
fn about_command(name: &str) -> Option<String> {
    let (_, usage, about) = COMMANDS.iter().find(|(own, ..)| *own == name)?;
    let usage = format!("{name} {usage}");
    Some(format!("{}\n  {about}\n", usage.trim_end()))
}

/// Explains built-in functions, and methods as `len` or `str.len`.
fn help_about(names: &[String]) -> Result<String, Failed> {
    let mut out = String::new();
    for name in names {
        let (owner, short) = name.split_once('.').unwrap_or(("", name));
        let before = out.len();
        for group in reference::GROUPS {
            let wanted = owner.is_empty() || owner == group.owner;
            for item in group.items.iter().filter(|i| wanted && i.name == short) {
                out += &format!("{}\n", item.signature(group.owner));
                for line in item.text().lines().filter(|line| !line.starts_with("```")) {
                    out += format!("  {line}").trim_end();
                    out.push('\n');
                }
            }
        }
        out += &about_command(name).unwrap_or_default();
        for (own, _, about) in FILES.iter().filter(|(own, ..)| own == name) {
            out += &format!("{own}\n  {about}\n");
        }
        if out.len() == before {
            return Err((format!("nothing is known about `{name}`"), 1));
        }
    }
    Ok(out)
}

fn help() -> String {
    let mut out = "Type a program and its arguments, or code such as `let x = 1;`.\n\n".to_owned();
    for (name, usage, about) in COMMANDS {
        out += &format!("  {:<22} {about}\n", format!("{name} {usage}"));
    }
    out.push('\n');
    for (name, _, about) in FILES {
        out += &format!("  {name:<22} {about}\n");
    }
    out.push('\n');
    for (key, about) in KEYS {
        out += &format!("  {key:<22} {about}\n");
    }
    out
}
