//! System clipboard for `ctrl+v` / `ctrl+y` in text fields.
//!
//! Bracketed paste (`Event::Paste`, what `cmd+v` sends) needs none of this; it is the fallback
//! for terminals that pass `ctrl+v` through as a key. macOS uses `pbpaste` / `pbcopy`; other
//! platforms report that the shortcut isn't available. Tests use an in-memory clipboard.

#[cfg(test)]
thread_local! {
    static FAKE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Sets the in-memory clipboard used by tests (`None` = empty / unavailable).
#[cfg(test)]
pub fn set_fake(text: Option<&str>) {
    FAKE.with(|f| *f.borrow_mut() = text.map(str::to_string));
}

#[cfg(test)]
pub fn paste() -> Result<String, String> {
    FAKE.with(|f| f.borrow().clone()).ok_or_else(|| "Clipboard is empty.".to_string())
}

#[cfg(test)]
pub fn copy(text: &str) -> Result<(), String> {
    set_fake(Some(text));
    Ok(())
}

#[cfg(all(not(test), target_os = "macos"))]
pub fn paste() -> Result<String, String> {
    let out = std::process::Command::new("pbpaste")
        .output()
        .map_err(|e| format!("Couldn't run pbpaste: {e}"))?;
    if !out.status.success() {
        return Err("pbpaste failed.".to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if text.is_empty() { Err("Clipboard is empty.".to_string()) } else { Ok(text) }
}

#[cfg(all(not(test), target_os = "macos"))]
pub fn copy(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't run pbcopy: {e}"))?;
    child
        .stdin
        .take()
        .ok_or_else(|| "pbcopy has no stdin.".to_string())?
        .write_all(text.as_bytes())
        .map_err(|e| format!("pbcopy failed: {e}"))?;
    let status = child.wait().map_err(|e| format!("pbcopy failed: {e}"))?;
    if status.success() { Ok(()) } else { Err("pbcopy failed.".to_string()) }
}

#[cfg(all(not(test), not(target_os = "macos")))]
pub fn paste() -> Result<String, String> {
    Err("ctrl+v needs macOS here — use your terminal's paste (e.g. ctrl+shift+v).".to_string())
}

#[cfg(all(not(test), not(target_os = "macos")))]
pub fn copy(_text: &str) -> Result<(), String> {
    Err("Copying to the clipboard is only supported on macOS.".to_string())
}
