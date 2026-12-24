#!/usr/bin/env rsh-run

/// Make a video smaller
pub fn shrink(file: path) -> Result<()> {
    let out = file.with_extension("small.mp4");
    cmd!("ffmpeg -i {file} -vcodec libx265 -crf 28 {out}").status()?.exit_ok()
}

/// Turn a video into a GIF, 720 wide by default
pub fn to_gif(file: path, width: Option<int>) -> Result<()> {
    let width = width.unwrap_or(720);
    let filter = "fps=10,scale={width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse";
    let out = file.with_extension("gif");
    cmd!("ffmpeg -i {file} -vf {filter} -loop 0 {out}").status()?.exit_ok()
}
