//! Compares the speed and memory of the script runner with bash and dash.

use std::path::Path;
use std::process::Command;

use crate::root;

pub fn run(program: &str) -> Result<(), String> {
    let program = Path::new(program).canonicalize();
    let program = program.map_err(|e| e.to_string())?.display().to_string();
    let results = std::env::temp_dir().join(format!("rsh-bench-{}.csv", std::process::id()));
    for name in ["hello", "loop", "calls", "programs"] {
        println!("== {name}");
        let own = format!("{name}.rsh");
        let other = format!("{name}.sh");
        let shells = [
            ("rsh", &*program, &own),
            ("dash", "dash", &other),
            ("bash", "bash", &other),
        ];

        let mut hyperfine = here("hyperfine");
        hyperfine.args(["-N", "--style", "none", "--warmup", "1"]);
        hyperfine.args(["--min-runs", "5", "--max-runs", "30", "--export-csv"]);
        hyperfine.arg(&results);
        for (shell, program, script) in shells {
            hyperfine.args(["-n", shell, &format!("{program} {script}")]);
        }
        crate::run(&mut hyperfine)?;
        let table = std::fs::read_to_string(&results).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&results);
        let mut rows = table.lines().map(|row| row.split(',').collect::<Vec<_>>());
        let titles = rows.next().ok_or("hyperfine wrote nothing")?;
        for row in rows {
            let time = |title: &str| {
                let column = titles.iter().position(|other| *other == title)?;
                Some(row.get(column)?.parse::<f64>().ok()? * 1000.0)
            };
            let (mean, fastest) = time("time_wall_clock_mean")
                .zip(time("time_wall_clock_min"))
                .ok_or("no times")?;
            println!("{:<5} {mean:8.2} ms, fastest {fastest:8.2} ms", row[0]);
        }

        // The programs they start use more memory than the shells do.
        if name == "programs" {
            continue;
        }
        for (shell, program, script) in shells {
            let output = here("time").args(["-f", "%M", program, script]).output();
            let output = output.map_err(|e| format!("time: {e}"))?;
            let text = String::from_utf8_lossy(&output.stderr).into_owned();
            let size = text
                .lines()
                .last()
                .and_then(|size| size.parse::<f64>().ok());
            println!("{shell:<5} {:8.1} MB", size.ok_or(text)? / 1024.0);
        }
    }
    Ok(())
}

fn here(program: &str) -> Command {
    let mut command = Command::new(program);
    command.current_dir(root().join("bench"));
    command
}
