shell::set_prompt(|p| {
    p.add(color::bold(color::blue(shell::path())));
    p.slow(|| color::purple(shell::branch().unwrap_or("")));
    p.new_line();
    let mark = if shell::status() == 0 { color::blue(">") } else { color::red(">") };
    p.add(color::bold(mark));
});
