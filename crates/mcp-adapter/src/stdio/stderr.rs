//! Bounded capture of a server's standard error.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const KEPT_BYTES: usize = 4 * 1024;
const KEPT_LINES: usize = 10;

#[derive(Default)]
struct Captured {
    bytes: VecDeque<u8>,
    closed: bool,
}

/// The end of what a server wrote to standard error.
#[derive(Clone, Default)]
pub struct StderrTail {
    shared: Arc<(Mutex<Captured>, Condvar)>,
}

impl StderrTail {
    /// Read `source` to its end on a new thread, keeping only the tail.
    pub(super) fn drain(mut source: impl Read + Send + 'static, forward: bool) -> Self {
        let tail = Self::default();
        let shared = tail.shared.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                let read = match source.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if forward {
                    let _ = std::io::stderr().write_all(&buffer[..read]);
                }
                if let Ok(mut captured) = shared.0.lock() {
                    captured.bytes.extend(&buffer[..read]);
                    let excess = captured.bytes.len().saturating_sub(KEPT_BYTES);
                    captured.bytes.drain(..excess);
                }
            }
            if let Ok(mut captured) = shared.0.lock() {
                captured.closed = true;
            }
            shared.1.notify_all();
        });
        tail
    }

    /// The last few lines, as printable text. Waits up to `wait` for the server
    /// to close the stream, so a process that just died is heard out.
    pub fn read(&self, wait: Duration) -> String {
        let Ok(captured) = self.shared.0.lock() else {
            return String::new();
        };
        let Ok((mut captured, _)) = self
            .shared
            .1
            .wait_timeout_while(captured, wait, |captured| !captured.closed)
        else {
            return String::new();
        };
        printable_tail(&String::from_utf8_lossy(captured.bytes.make_contiguous()))
    }
}

/// Drop terminal escape sequences and control characters and keep the last
/// lines. The text comes from the server and is only ever shown as its output.
fn printable_tail(text: &str) -> String {
    let mut clean = String::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\u{1b}' {
            if characters.next_if_eq(&'[').is_some() {
                for next in characters.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if character == '\n' || character == '\t' || !character.is_control() {
            clean.push(character);
        }
    }
    let lines: Vec<&str> = clean
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(KEPT_LINES)..].join("\n")
}

#[cfg(test)]
mod tests;
