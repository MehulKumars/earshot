//! What TopBar, Waybar and `earshot status` show. A small key=value file, rewritten every
//! second while recording: if it goes stale, the recorder is gone and nothing shows as recording.
use std::{collections::HashMap, path::PathBuf, time::Duration};

pub fn runtime_dir() -> PathBuf {
    if std::env::var_os("EARSHOT_HOME").is_none() {
        if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|_| !cfg!(windows)) {
            return PathBuf::from(d).join("earshot");
        }
    }
    earshot_core::config::home()
}
pub fn file() -> PathBuf {
    runtime_dir().join("status.txt")
}

pub type Status = HashMap<String, String>;

pub fn read() -> Status {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let mut s: Status = text.lines().filter_map(|l| l.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect();
    let age = std::fs::metadata(file()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
    let busy = matches!(s.get("state").map(String::as_str), Some("recording" | "paused" | "saving"));
    if s.is_empty() || (busy && age > Duration::from_secs(8)) || (!busy && age > Duration::from_secs(10)) {
        s.insert("state".into(), "idle".into());
    }
    s
}

pub fn write(fields: &[(&str, String)]) {
    let state = &fields[0].1;
    // A new recording may have started while the last one was still saving. It owns the file now.
    if state != "recording" && state != "paused" {
        let old = read();
        if matches!(old["state"].as_str(), "recording" | "paused") && old.get("pid").is_some_and(|p| *p != std::process::id().to_string()) {
            return;
        }
    }
    let mut o = String::new();
    for (k, v) in fields {
        o += &format!("{k}={}\n", v.replace(['\r', '\n'], " "));
    }
    o += &format!("pid={}\n", std::process::id());
    let _ = std::fs::create_dir_all(runtime_dir());
    let _ = earshot_core::write_atomic(&file(), o.as_bytes());
}

/// Tells TopBar to look now instead of at its next tick.
pub fn announce() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, RegisterWindowMessageW, HWND_BROADCAST};
        let name: Vec<u16> = "EarshotStatus\0".encode_utf16().collect();
        PostMessageW(HWND_BROADCAST, RegisterWindowMessageW(name.as_ptr()), 0, 0);
    }
    #[cfg(not(windows))]
    {
        // Waybar redraws a module when it gets its signal (see the README).
        let _ = std::process::Command::new("pkill").args(["-RTMIN+9", "-x", "waybar"]).status();
    }
}
