use std::{shell, style};

fn main() {
    shell::set_prompt(|p| {
        p.add(style::bold(style::blue(shell::path())));
        p.slow(|| style::purple(shell::branch().unwrap_or("")));
        p.align_right();
        let took = shell::duration();
        if took.as_secs_f64() >= 1.0 {
            p.add(style::grey("took {took}"));
        }
        p.clock();
        p.new_line();
        let mark = if shell::status() == 0 { style::blue(">") } else { style::red(">") };
        p.add(style::bold(mark));
    });
    shell::set_footer(|p| p.new_line());
}
