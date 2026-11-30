//! Running external programs (winget, Ludusavi, PowerShell, powercfg ...).
//!
//! Every child process is started without a console window, its output is
//! read as UTF-8 (lossy), and long-running ones can be cancelled.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::error::{Error, Result};

/// Output of a finished program.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Exit code, if the program exited normally.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Creates a [`Command`] that won't flash a console window.
pub fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn program_name(cmd: &Command) -> String {
    cmd.get_program().to_string_lossy().into_owned()
}

/// Runs a program to completion and captures its output.
pub fn run(mut cmd: Command) -> Result<Output> {
    let program = program_name(&cmd);
    tracing::debug!(?cmd, "run");
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| not_found_or(&program, e))?;
    Ok(Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn not_found_or(program: &str, e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Error::NotInstalled(program.to_string())
    } else {
        Error::Command {
            program: program.to_string(),
            message: e.to_string(),
        }
    }
}

/// Runs a program and calls `on_line` for every line it prints (stdout and
/// stderr, split on `\n` and `\r` so progress spinners show up as lines).
/// The program is killed if `cancel` becomes true.
pub fn run_streaming(
    cmd: Command,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<Output> {
    stream(cmd, cancel, None, on_line)
}

/// [`run_streaming`], but stops the program when its output shows no
/// progress for `idle`: no new line with a letter or digit in it (spinner
/// frames don't count, a changing percentage does).
pub fn run_streaming_idle(
    cmd: Command,
    cancel: &AtomicBool,
    idle: Duration,
    on_line: impl FnMut(&str),
) -> Result<Output> {
    stream(cmd, cancel, Some(idle), on_line)
}

fn stream(
    mut cmd: Command,
    cancel: &AtomicBool,
    idle: Option<Duration>,
    mut on_line: impl FnMut(&str),
) -> Result<Output> {
    let program = program_name(&cmd);
    tracing::debug!(?cmd, "run (streaming)");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| not_found_or(&program, e))?;

    let (tx, rx) = std::sync::mpsc::channel::<(bool, Vec<u8>)>();
    let mut readers = Vec::new();
    for (is_err, pipe) in [
        (
            false,
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
        (
            true,
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
    ] {
        if let Some(mut pipe) = pipe {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((is_err, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            }));
        }
    }
    drop(tx);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut pending = Vec::new();
    let flush_lines = |pending: &mut Vec<u8>, on_line: &mut dyn FnMut(&str), all: bool| {
        while let Some(pos) = pending.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            let text = text.trim();
            if !text.is_empty() {
                on_line(text);
            }
        }
        if all && !pending.is_empty() {
            let text = String::from_utf8_lossy(pending).trim().to_string();
            if !text.is_empty() {
                on_line(&text);
            }
            pending.clear();
        }
    };

    let mut killed = false;
    let mut stalled = false;
    let last_change = std::cell::Cell::new(std::time::Instant::now());
    let mut last_line = String::new();
    let mut watch = |line: &str| {
        if line.chars().any(|c| c.is_alphanumeric()) && line != last_line {
            last_line = line.to_string();
            last_change.set(std::time::Instant::now());
        }
        on_line(line);
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((is_err, chunk)) => {
                if is_err {
                    stderr.extend_from_slice(&chunk);
                } else {
                    stdout.extend_from_slice(&chunk);
                }
                pending.extend_from_slice(&chunk);
                flush_lines(&mut pending, &mut watch, false);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if killed {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            killed = true;
        } else if idle.is_some_and(|limit| last_change.get().elapsed() >= limit) {
            let _ = child.kill();
            killed = true;
            stalled = true;
        }
    }
    flush_lines(&mut pending, &mut watch, true);
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| not_found_or(&program, e))?;
    if stalled {
        let minutes = idle.map(|d| d.as_secs().div_ceil(60)).unwrap_or_default();
        return Err(Error::Command {
            program,
            message: format!("showed no progress for {minutes} min, so it was stopped"),
        });
    }
    if killed {
        return Err(Error::Cancelled);
    }
    Ok(Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// A PowerShell command (Windows PowerShell 5.1, always present on Windows 11)
/// that prints UTF-8.
pub fn powershell_command(script: &str) -> Command {
    let mut cmd = command("powershell.exe");
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}"
    );
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    cmd
}

/// Runs a PowerShell script and fails if it exits with an error.
pub fn powershell(script: &str) -> Result<Output> {
    let out = run(powershell_command(script))?;
    if !out.success() {
        return Err(Error::Command {
            program: "PowerShell".into(),
            message: first_line(&out.stderr)
                .unwrap_or("unknown error")
                .to_string(),
        });
    }
    Ok(out)
}

/// Runs a PowerShell expression and parses its result as JSON.
/// The expression's output is always wrapped in an array, so `T` should be a
/// `Vec<_>`.
pub fn powershell_json<T: DeserializeOwned>(expression: &str) -> Result<T> {
    let out = powershell(&format!(
        "ConvertTo-Json -Compress -Depth 5 -InputObject @({expression})"
    ))?;
    let text = out.stdout.trim();
    let text = if text.is_empty() { "[]" } else { text };
    serde_json::from_str(text).map_err(|e| Error::parse("PowerShell output", e))
}

/// For `#[serde(deserialize_with = ...)]`: PowerShell 5.1 prints a list with
/// one item as that item, and an empty one as `null`.
pub fn one_or_many<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    use serde::Deserialize;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        Many(Vec<T>),
        One(T),
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(d)? {
        Some(OneOrMany::Many(v)) => v,
        Some(OneOrMany::One(x)) => vec![x],
        None => Vec::new(),
    })
}

/// Quotes a string for use inside a PowerShell single-quoted literal.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// First non-empty line of a text, trimmed.
pub fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_escapes_single_quotes() {
        assert_eq!(ps_quote("it's"), "'it''s'");
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(first_line("\n  \n hello \nworld"), Some("hello"));
        assert_eq!(first_line("  "), None);
    }

    #[cfg(windows)]
    #[test]
    fn streaming_splits_lines() {
        let mut cmd = command("cmd.exe");
        cmd.args(["/C", "echo one&& echo two"]);
        let mut lines = Vec::new();
        let out =
            run_streaming(cmd, &AtomicBool::new(false), |l| lines.push(l.to_string())).unwrap();
        assert!(out.success());
        assert_eq!(lines, ["one", "two"]);
    }

    #[cfg(windows)]
    #[test]
    fn streaming_stops_a_program_without_progress() {
        let mut cmd = command("cmd.exe");
        cmd.args([
            "/C",
            "echo start&& ping -n 4 127.0.0.1 >nul 2>nul&& echo end",
        ]);
        let mut lines = Vec::new();
        let err = run_streaming_idle(
            cmd,
            &AtomicBool::new(false),
            Duration::from_millis(500),
            |l| lines.push(l.to_string()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no progress"), "{err}");
        assert_eq!(lines, ["start"]);
    }

    #[test]
    fn missing_program_is_not_installed() {
        let err = run(command("definitely-not-a-real-program-ngplus")).unwrap_err();
        assert!(matches!(err, Error::NotInstalled(_)));
    }
}
