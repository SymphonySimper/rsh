fn main() -> Result<()> {
    for i in 0..200 {
        cmd!("true").status()?.exit_ok()?;
    }
    Ok(())
}
