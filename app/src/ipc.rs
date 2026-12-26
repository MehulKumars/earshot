//! How a second `earshot` talks to the one that is recording: a named pipe on Windows, a
//! socket in your private runtime folder on Linux. Never the network.
use anyhow::Result;
use interprocess::local_socket::{prelude::*, ListenerOptions, Name, Stream};
use std::{io::{BufRead, BufReader, Write}, sync::mpsc::Sender};

#[cfg(windows)]
fn name() -> Result<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
    Ok(format!("earshot-{user}").to_ns_name::<GenericNamespaced>()?)
}
#[cfg(not(windows))]
fn name() -> Result<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    Ok(crate::status::runtime_dir().join("control.sock").to_fs_name::<GenericFilePath>()?)
}

/// Ok(false) when nothing is recording.
pub fn send(cmd: &str) -> Result<bool> {
    let Ok(mut s) = Stream::connect(name()?) else { return Ok(false) };
    s.write_all(format!("{}\n", cmd.replace(['\r', '\n'], " ")).as_bytes())?;
    Ok(true)
}

/// Fails when another recording is already running, so there is only ever one.
pub fn listen(tx: Sender<String>) -> Result<()> {
    #[cfg(not(windows))]
    std::fs::create_dir_all(crate::status::runtime_dir())?;
    if Stream::connect(name()?).is_ok() {
        anyhow::bail!("already recording");
    }
    let l = ListenerOptions::new().name(name()?).try_overwrite(true).create_sync()?;
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(c).read_line(&mut line).is_err() || line.trim().is_empty() { continue }
            // After a stop, step aside at once, so the next click starts a new recording even
            // while this one is still saving.
            if tx.send(line.trim().into()).is_err() || line.trim() == "stop" { return }
        }
    });
    Ok(())
}
