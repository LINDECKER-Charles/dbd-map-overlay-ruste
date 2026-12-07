//! In-memory debug log of the UI, attached to `save_debug_log`. Bounded like
//! upstream: 2000 entries of at most 500 characters.

use std::cell::RefCell;
use std::collections::VecDeque;

const MAX_ENTRIES: usize = 2000;
const MAX_CHARS: usize = 500;

thread_local! {
    static LINES: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
}

fn now_iso() -> String {
    js_sys::Date::new_0().to_iso_string().as_string().unwrap_or_default()
}

pub fn log(message: impl Into<String>) {
    let mut message: String = message.into();
    let total = message.chars().count();
    if total > MAX_CHARS {
        let cut: String = message.chars().take(MAX_CHARS).collect();
        message = format!("{cut}... [truncated {} chars]", total - MAX_CHARS);
    }
    let line = format!("[DEBUG] {} - {message}", now_iso());
    web_sys::console::debug_1(&line.as_str().into());
    LINES.with(|lines| {
        let mut lines = lines.borrow_mut();
        if lines.len() == MAX_ENTRIES {
            lines.pop_front();
        }
        lines.push_back(line);
    });
}

pub fn dump() -> String {
    LINES.with(|lines| lines.borrow().iter().map(String::as_str).collect::<Vec<_>>().join("\n"))
}
