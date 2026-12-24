use std::{shell, style};

fn main() {
    shell::set_prompt(|p| {
        p.add(style::bold(style::blue(shell::path())));
        p.slow(|| style::purple(shell::branch().unwrap_or("")));
        p.new_line();
        let mark = if shell::status() == 0 { style::blue(">") } else { style::red(">") };
        p.add(style::bold(mark));
    });
}
