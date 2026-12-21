use std::{
    fs::OpenOptions,
    io::{BufRead, BufReader, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use serde::Serialize;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

use crate::AppResult;

#[derive(Serialize)]
struct ReadyMessage<'a> {
    version: u8,
    event: &'static str,
    context: &'a str,
    process_id: u32,
    workspace: &'a Path,
    access: &'static str,
    readonly: &'a [PathBuf],
}

pub fn validate(pipe: &str, context: &str) -> AppResult<()> {
    let suffix = pipe
        .strip_prefix(r"\\.\pipe\mxcshell-ready-")
        .ok_or("Invalid readiness pipe.")?;
    if suffix.len() != 32
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || context.len() != 64
        || !context
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Invalid readiness pipe or context.".into());
    }
    Ok(())
}

// Optional generic integration channel. It is used only after this Controller
// has successfully checked a Worker with the same request and policy.
pub fn report(
    pipe: &str,
    context: &str,
    workspace: &Path,
    writable: bool,
    refs: &[PathBuf],
) -> AppResult<()> {
    validate(pipe, context)?;
    let message = ReadyMessage {
        version: 1,
        event: "worker_ready",
        context,
        process_id: std::process::id(),
        workspace,
        access: if writable { "rw" } else { "ro" },
        readonly: refs,
    };
    let mut payload = serde_json::to_vec(&message)?;
    if payload.len() > 65536 {
        return Err("Readiness message exceeds limit.".into());
    }
    payload.push(b'\n');
    let pipe = pipe.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let mut stream = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&pipe)
                .map_err(|e| e.to_string())?;
            stream
                .write_all(&payload)
                .and_then(|_| stream.flush())
                .map_err(|e| e.to_string())?;
            let mut response = String::new();
            BufReader::new(stream)
                .take(256)
                .read_line(&mut response)
                .map_err(|e| e.to_string())?;
            if response.trim_end() != r#"{"type":"ack"}"# {
                return Err("Invalid readiness acknowledgement.".into());
            }
            Ok(())
        })();
        let _ = sender.send(result);
    });
    receiver
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "Readiness channel timed out.")?
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readiness_names_are_bounded_and_local() {
        let pipe = format!(r"\\.\pipe\mxcshell-ready-{}", "a".repeat(32));
        let context = "b".repeat(64);
        assert!(validate(&pipe, &context).is_ok());
        assert!(
            validate(
                r"\\server\pipe\mxcshell-ready-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                &context
            )
            .is_err()
        );
        assert!(validate(&format!("{pipe}extra"), &context).is_err());
        assert!(validate(&pipe, "short").is_err());
    }
}
