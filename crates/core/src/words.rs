//! The words of a command, with the values of the script in them.

use crate::ast::Redirect;
use crate::bytecode::{CommandPlan, PlanPart, PlanWord, StagePlan};
use crate::commands::{Failed, Step, reason};
use crate::glob;
use crate::value::Value;

/// Fills in the arguments of a command.
pub fn resolve(plan: &CommandPlan, args: &[Value]) -> Result<Vec<Step>, Failed> {
    plan.stages
        .iter()
        .map(|stage| prepare(stage, args))
        .collect()
}

fn prepare(stage: &StagePlan, args: &[Value]) -> Result<Step, Failed> {
    let mut words = Vec::with_capacity(stage.words.len());
    for word in &stage.words {
        if let [PlanPart::Splice(arg)] = word.parts.as_slice() {
            if let Value::List(items) = &args[*arg as usize] {
                words.extend(items.iter().map(shown));
            }
        } else if word.glob {
            let pattern = build(word, args)?;
            let found = glob::find(&pattern)
                .map_err(|e| (format!("cannot search `{pattern}`: {}", reason(&e)), 1))?;
            if found.is_empty() {
                return Err((format!("no files match `{pattern}`"), 1));
            }
            words.extend(found);
        } else {
            words.push(build(word, args)?);
        }
    }
    let mut words = words.into_iter();
    let program = words
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ("there is no program to run".to_owned(), 127))?;
    let redirects = stage.redirects.iter();
    let redirects = redirects.map(|(kind, word)| {
        let mut target = build(word, args)?;
        // At the prompt, text is like the output of a program.
        if *kind == Redirect::Text && !target.ends_with('\n') {
            target.push('\n');
        }
        Ok((*kind, target))
    });
    Ok(Step {
        external: stage.external,
        program,
        args: words.collect(),
        redirects: redirects.collect::<Result<_, Failed>>()?,
        pipes_errors: stage.pipes_errors,
        env: Vec::new(),
        dir: None,
    })
}

fn build(word: &PlanWord, args: &[Value]) -> Result<String, Failed> {
    let mut out = String::new();
    for part in &word.parts {
        match part {
            PlanPart::Text(text) => out.push_str(text),
            PlanPart::Arg(arg) | PlanPart::Splice(arg) => {
                out.push_str(&shown(&args[*arg as usize]))
            }
            PlanPart::Home => {
                let home = std::env::home_dir().ok_or(("there is no home directory".into(), 1))?;
                out.push_str(&home.to_string_lossy());
            }
        }
    }
    Ok(out)
}

fn shown(value: &Value) -> String {
    let mut out = String::new();
    // Arguments are never structs or enums, so there are no names to look up.
    value.show(&[], &mut out);
    out
}
