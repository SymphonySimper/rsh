//! Where the items of the finder come from.

use std::io::{self, BufRead};
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

/// Items that arrive in groups.
pub type Items = Receiver<Vec<String>>;

/// Items that a program writes, one on each line.
pub fn lines(input: impl io::Read + Send + 'static) -> Items {
    let (sender, receiver) = sync_channel(64);
    std::thread::spawn(move || {
        let mut input = io::BufReader::with_capacity(1 << 16, input);
        let mut group = Vec::new();
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line).is_ok_and(|len| len > 0) {
            let text = String::from_utf8_lossy(&line);
            group.push(text.trim_end_matches(['\n', '\r']).to_owned());
            line.clear();
            // Do not hold lines back when the next one is not here yet.
            let waits = !input.buffer().contains(&b'\n');
            if (waits || group.len() == 256) && sender.send(std::mem::take(&mut group)).is_err() {
                return;
            }
        }
    });
    receiver
}

pub fn from_list(items: Vec<String>) -> Items {
    let (sender, receiver) = sync_channel(1);
    // There is room for one, and nobody has dropped the other end.
    let _ = sender.send(items);
    receiver
}

/// Finds files or directories below here, leaving out what git ignores.
pub fn files(only_dirs: bool) -> Items {
    // With a limit, a huge tree cannot fill the memory ahead of the screen.
    let (sender, receiver) = sync_channel(64);
    std::thread::spawn(move || walk(only_dirs, &sender));
    receiver
}

fn walk(only_dirs: bool, sender: &SyncSender<Vec<String>>) {
    let mut group = Vec::new();
    for entry in ignore::Walk::new(".").flatten() {
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        if entry.depth() == 0 || is_dir != only_dirs {
            continue;
        }
        let path = entry.path().strip_prefix(".").unwrap_or(entry.path());
        let Some(path) = Path::to_str(path) else {
            continue;
        };
        group.push(path.to_owned());
        if group.len() == 256 && sender.send(std::mem::take(&mut group)).is_err() {
            // The finder is closed.
            return;
        }
    }
    let _ = sender.send(group);
}
