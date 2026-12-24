#!/usr/bin/env rsh-run

/// Read the text in an image, by default from the clipboard and in English
fn main(image: Option<path>, lang: Option<str>) -> Result<()> {
    let lang = lang.unwrap_or("eng");
    match image {
        Some(image) => cmd!("tesseract {image} - -l {lang}").status()?.exit_ok(),
        None => cmd!("wl-paste").pipe(cmd!("tesseract stdin - -l {lang}")).status()?.exit_ok(),
    }
}
