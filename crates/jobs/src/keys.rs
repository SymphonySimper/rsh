//! Turns key presses back into the bytes that programs expect.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// `application` is the cursor key mode that full-screen programs ask for.
pub fn encode(key: KeyEvent, application: bool) -> Vec<u8> {
    let mods = key.modifiers;
    let alt = mods.contains(KeyModifiers::ALT);
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    // How terminals number modifiers: 1, plus a bit for each.
    let number =
        1 + u8::from(mods.contains(KeyModifiers::SHIFT)) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let letter = |c: char| match (number, application) {
        (1, true) => format!("\x1bO{c}").into_bytes(),
        (1, false) => format!("\x1b[{c}").into_bytes(),
        _ => format!("\x1b[1;{number}{c}").into_bytes(),
    };
    let tilde = |code: u8| match number {
        1 => format!("\x1b[{code}~").into_bytes(),
        _ => format!("\x1b[{code};{number}~").into_bytes(),
    };
    let plain = |byte: u8| if alt { vec![0x1b, byte] } else { vec![byte] };
    match key.code {
        // AltGr arrives as Ctrl+Alt on Windows, and types a character.
        KeyCode::Char(c) if ctrl && !(alt && !c.is_ascii_alphanumeric()) => {
            match c.to_ascii_lowercase() {
                c @ 'a'..='z' => plain(c as u8 & 0x1f),
                ' ' | '@' | '2' => plain(0),
                '[' | '3' => plain(0x1b),
                '\\' | '4' => plain(0x1c),
                ']' | '5' => plain(0x1d),
                '^' | '6' => plain(0x1e),
                '_' | '7' | '/' => plain(0x1f),
                '8' => plain(0x7f),
                _ => Vec::new(),
            }
        }
        KeyCode::Char(c) => {
            let mut bytes = if alt && !ctrl { vec![0x1b] } else { Vec::new() };
            bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
            bytes
        }
        KeyCode::Enter => plain(b'\r'),
        KeyCode::Tab => plain(b'\t'),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => plain(if ctrl { 0x08 } else { 0x7f }),
        KeyCode::Esc => plain(0x1b),
        KeyCode::Up => letter('A'),
        KeyCode::Down => letter('B'),
        KeyCode::Right => letter('C'),
        KeyCode::Left => letter('D'),
        KeyCode::Home => letter('H'),
        KeyCode::End => letter('F'),
        KeyCode::Insert => tilde(2),
        KeyCode::Delete => tilde(3),
        KeyCode::PageUp => tilde(5),
        KeyCode::PageDown => tilde(6),
        KeyCode::F(n @ 1..=4) if number == 1 => {
            format!("\x1bO{}", char::from(b'O' + n)).into_bytes()
        }
        KeyCode::F(n @ 1..=4) => format!("\x1b[1;{number}{}", char::from(b'O' + n)).into_bytes(),
        KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n) - 5]),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_keys() {
        let key = |code, mods| encode(KeyEvent::new(code, mods), false);
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(key(KeyCode::Char('é'), none), "é".as_bytes());
        assert_eq!(key(KeyCode::Char('c'), ctrl), [3]);
        assert_eq!(key(KeyCode::Char('x'), KeyModifiers::ALT), b"\x1bx");
        assert_eq!(key(KeyCode::Char('@'), ctrl | KeyModifiers::ALT), b"@");
        assert_eq!(key(KeyCode::Up, none), b"\x1b[A");
        assert_eq!(key(KeyCode::Left, ctrl), b"\x1b[1;5D");
        assert_eq!(key(KeyCode::F(1), none), b"\x1bOP");
        assert_eq!(key(KeyCode::F(12), none), b"\x1b[24~");
        assert_eq!(encode(KeyEvent::new(KeyCode::Up, none), true), b"\x1bOA");
    }
}
