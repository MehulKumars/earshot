mod capture;
mod ipc;
mod record;
mod status;

use anyhow::{bail, Context, Result};
use earshot_core::{clock, config::{self, Config}};
use std::{path::{Path, PathBuf}, process::Command};

const HELP: &str = "\
Earshot records your calls and writes down who said what, in English and Hindi.

  earshot toggle          start recording, or stop and save
  earshot start | stop
  earshot pause           go off the record, and back on
  earshot mark [note]     flag this moment in the transcript
  earshot status          what it's doing now
  earshot live            watch the words as they come in

  earshot copy            copy the last transcript, ready to paste into any AI
  earshot notice          copy a message telling people you're recording
  earshot open [last|calls|dictionary|settings]
  earshot transcribe [folder]   transcribe a call that only has audio

  earshot key             save your Soniox key
  earshot waybar          status for a Waybar module
  earshot install         put earshot where TopBar looks for it (Windows)
";
const NOTICE: &str = "Heads up: I'm recording and transcribing this call so I can take notes. Tell me if you'd rather I didn't.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("earshot: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let rest = args.get(1..).unwrap_or_default().join(" ");
    match args.first().map(String::as_str).unwrap_or("help") {
        "record" => record::run()?, // the background process itself
        "toggle" => if !ipc::send("stop")? { spawn()? },
        "start" => if status::read()["state"] == "recording" { println!("Already recording.") } else { spawn()? },
        "stop" => need(ipc::send("stop")?)?,
        "pause" => need(ipc::send("pause")?)?,
        "mark" => need(ipc::send(&format!("mark {rest}"))?)?,
        "status" => {
            let s = status::read();
            let g = |k: &str| s.get(k).cloned().unwrap_or_default();
            println!("{}{}", s["state"], if g("elapsed").is_empty() || s["state"] == "idle" { String::new() } else { format!(" {}, {}", g("title"), secs(&g("elapsed"))) });
            if !g("problem").is_empty() && s["state"] != "idle" { println!("{}", g("problem")) }
        }
        "live" => live(),
        "waybar" => println!("{}", waybar()),
        "copy" => {
            let f = last()?.join("transcript.md");
            clipboard(&std::fs::read_to_string(&f).with_context(|| format!("can't read {}", f.display()))?)?;
        }
        "notice" => clipboard(NOTICE)?,
        "open" => {
            let cfg = Config::load()?;
            let p = match rest.as_str() {
                "" | "last" => last()?,
                "calls" => { std::fs::create_dir_all(cfg.calls_dir())?; cfg.calls_dir() }
                "dictionary" => config::dictionary_file(),
                "settings" => config::settings_file(),
                x => bail!("can't open \"{x}\""),
            };
            open(&p)?;
        }
        "transcribe" => {
            let dir = if rest.is_empty() { last()? } else { PathBuf::from(rest) };
            let key = config::soniox_key().context("add your key first: earshot key")?;
            println!("Transcribing {}", dir.display());
            earshot_core::refill::run(&Config::load()?, key, &dir)?;
            println!("Done.");
        }
        "key" => {
            Config::load()?;
            println!("Paste your Soniox key (from console.soniox.com) and press Enter. It won't show.");
            let k = rpassword::read_password()?;
            if k.trim().is_empty() { bail!("nothing pasted, nothing saved") }
            config::save_secret("soniox", &k)?;
            println!("Saved in your system's password store.");
        }
        "install" => install()?,
        "help" | "--help" | "-h" => print!("{HELP}"),
        "--version" | "-V" => println!("earshot {}", env!("CARGO_PKG_VERSION")),
        x => bail!("don't know \"{x}\". Try: earshot help"),
    }
    Ok(())
}

fn need(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { bail!("nothing is being recorded") }
}
fn secs(s: &str) -> String {
    clock(s.parse::<u64>().unwrap_or(0) * 1000)
}
fn last() -> Result<PathBuf> {
    let p = std::fs::read_to_string(config::home().join("last.txt")).context("no calls recorded yet")?;
    Ok(PathBuf::from(p.trim()))
}

/// Starts the recorder on its own, so it outlives the terminal or bar that started it.
fn spawn() -> Result<()> {
    use std::process::Stdio;
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("record").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000 | 0x0000_0200); // no window, own group
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c.spawn()?;
    Ok(())
}

fn live() {
    use std::io::Write;
    let mut shown = String::new();
    loop {
        let s = status::read();
        let g = |k: &str| s.get(k).map(String::as_str).unwrap_or("");
        let now = match s["state"].as_str() {
            "recording" => format!("● {}  {}", secs(g("elapsed")), if g("live").is_empty() { g("problem") } else { g("live") }),
            "paused" => format!("‖ {}  off the record", secs(g("elapsed"))),
            other => other.to_string(),
        };
        if now != shown {
            print!("\r\x1b[2K{now}");
            let _ = std::io::stdout().flush();
            shown = now;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn waybar() -> serde_json::Value {
    let s = status::read();
    let g = |k: &str| s.get(k).map(String::as_str).unwrap_or("");
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let state = s["state"].as_str();
    let text = match state {
        "recording" => format!("● {}", secs(g("elapsed"))),
        "paused" => format!("‖ {}", secs(g("elapsed"))),
        "saving" => "Saving".into(),
        "saved" => "Saved".into(),
        "error" => "Not recording".into(),
        _ => "○".into(),
    };
    let tip = match state {
        "idle" => "Click to record this call".to_string(),
        _ => [g("title"), g("live"), g("problem")].iter().filter(|x| !x.is_empty()).map(|x| esc(x)).collect::<Vec<_>>().join("\n"),
    };
    serde_json::json!({"text": text, "tooltip": tip, "class": state})
}

#[cfg(windows)]
fn system32(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join(exe)
}
#[cfg(windows)]
fn clipboard(text: &str) -> Result<()> {
    use std::io::Write;
    let mut c = Command::new(system32("System32\\clip.exe")).stdin(std::process::Stdio::piped()).spawn()?;
    // clip.exe reads UTF-16 when it starts with a byte order mark. Anything else garbles Hindi.
    let b: Vec<u8> = "\u{feff}".encode_utf16().chain(text.replace('\n', "\r\n").encode_utf16()).flat_map(u16::to_le_bytes).collect();
    c.stdin.take().unwrap().write_all(&b)?;
    c.wait()?;
    Ok(())
}
#[cfg(not(windows))]
fn clipboard(text: &str) -> Result<()> {
    use std::io::Write;
    for (exe, args) in [("wl-copy", &[][..]), ("xclip", &["-selection", "clipboard"][..])] {
        if let Ok(mut c) = Command::new(exe).args(args).stdin(std::process::Stdio::piped()).spawn() {
            c.stdin.take().unwrap().write_all(text.as_bytes())?;
            if c.wait()?.success() { return Ok(()) }
        }
    }
    bail!("install wl-clipboard to copy")
}
fn open(p: &Path) -> Result<()> {
    if !p.exists() { bail!("{} isn't there any more", p.display()) }
    #[cfg(windows)]
    {
        // Settings files often have no app set for them.
        let text = p.extension().is_some_and(|e| e == "toml" || e == "txt");
        Command::new(system32(if text { "System32\\notepad.exe" } else { "explorer.exe" })).arg(p).spawn()?;
    }
    #[cfg(not(windows))]
    Command::new("xdg-open").arg(p).spawn().context("xdg-open is missing")?;
    Ok(())
}
#[cfg(windows)]
fn install() -> Result<()> {
    Config::load()?;
    let to = config::home().join("earshot.exe");
    let me = std::env::current_exe()?;
    if me != to {
        std::fs::copy(&me, &to).context("couldn't copy. Stop recording first, then try again")?;
    }
    println!("Installed to {}\nTopBar shows the record button within a few seconds.\nNext, add your speech key: \"{}\" key", to.display(), to.display());
    Ok(())
}
#[cfg(not(windows))]
fn install() -> Result<()> {
    bail!("on Linux, copy earshot to ~/.local/bin and add the Waybar module from the README")
}
