//! The minimal rsh script runner.

use std::collections::BTreeMap;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::sync::Arc;

use rsh_core::{Launch, NOT_VALID, Source};

const USAGE: &str = "\
Usage: rsh-run [--check] <script> [args...]
       rsh-run -c <code> [args...]

Checks a whole script, then runs it.

  --check    only check it
  -c         take the script from the command line
  --help     show this
  --version  show the version
";

#[expect(
    clippy::disallowed_methods,
    reason = "the script to run, and the end of it"
)]
fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(|arg| {
        // Arguments that are not valid text are rare; keep what can be read.
        arg.to_string_lossy().into_owned()
    });
    let mut check_only = false;
    let (file, src) = loop {
        match args.next().as_deref() {
            None => return usage(),
            Some("--help" | "-h") => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("--version" | "-V") => {
                println!("rsh-run {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--check") => check_only = true,
            Some("-c") => match args.next() {
                Some(code) => break ("-c".to_owned(), code),
                None => return usage(),
            },
            Some(flag) if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`\n");
                return usage();
            }
            Some(path) => match std::fs::read_to_string(path) {
                Ok(src) => break (path.to_owned(), src),
                Err(e) => {
                    eprintln!("error: cannot read `{path}`: {e}");
                    return ExitCode::from(NOT_VALID as u8);
                }
            },
        }
    };

    let source = Source {
        file: &file,
        text: &src,
        loose: file == "-c",
    };
    if check_only {
        return ExitCode::from(source.check() as u8);
    }
    let stdout = io::stdout();
    let code = source.launch(Launch {
        typed: &format!("rsh-run {file}"),
        args: args.collect(),
        live: stdout.is_terminal(),
        out: Box::new(stdout),
        env: BTreeMap::new(),
        interrupt: Arc::default(),
        host: None,
    });
    // Skip freeing everything one by one: the system does it at once.
    std::process::exit(code)
}

fn usage() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(NOT_VALID as u8)
}
