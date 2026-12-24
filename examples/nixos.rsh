use std::os;

/// Rebuild the system, by default for this computer
#[cfg(target_os = "linux")]
pub fn build_system(host: Option<str>) -> Result<()> {
    let host = host.unwrap_or(os::hostname());
    cmd!("sudo nixos-rebuild switch --flake .#{host}").status()?.exit_ok()
}

/// Delete old generations, of the system and of this user
#[cfg(target_os = "linux")]
pub fn clean() -> Result<()> {
    cmd!("sudo nix-collect-garbage -d").status()?.exit_ok()?;
    cmd!("nix-collect-garbage -d").status()?.exit_ok()
}

/// Format the code
#[cfg(not(target_os = "windows"))]
pub fn fmt(args: List<str>) -> Result<()> {
    cmd!("nix fmt {..args}").status()?.exit_ok()
}

#[cfg(target_os = "linux")]
pub fn gnome_nested_shell() -> Result<()> {
    cmd!("dbus-run-session gnome-shell --devkit --wayland").env("SHELL_DEBUG", "all").status()?.exit_ok()
}
