//! The boundary to `app/worker.mjs`. The module imports nothing, so this pair
//! of byte buffers is all it can read or change.

use std::cell::RefCell;

use crate::worker::{Worker, READY};

thread_local! {
    static WORKER: RefCell<Worker> = RefCell::default();
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Reserve the buffer for one input line and return its address.
#[no_mangle]
pub extern "C" fn reserve(length: usize) -> *mut u8 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.resize(length, 0);
        buffer.as_mut_ptr()
    })
}

/// Handle the line in the buffer. The output replaces it: zero or more lines,
/// each ending in a newline. Returns its length, negated minus one on stop.
#[no_mangle]
pub extern "C" fn handle() -> i32 {
    let line = BUFFER.with_borrow(|buffer| String::from_utf8_lossy(buffer).into_owned());
    let reply = WORKER.with_borrow_mut(|worker| worker.handle(&line));
    let length = store(&reply.lines);
    if reply.stop {
        -length - 1
    } else {
        length
    }
}

/// Put the first line the worker must send into the buffer.
#[no_mangle]
pub extern "C" fn ready() -> i32 {
    store(&[READY.to_string()])
}

#[no_mangle]
pub extern "C" fn output() -> *const u8 {
    BUFFER.with_borrow(|buffer| buffer.as_ptr())
}

fn store(lines: &[String]) -> i32 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        for line in lines {
            buffer.extend_from_slice(line.as_bytes());
            buffer.push(b'\n');
        }
        buffer.len() as i32
    })
}
