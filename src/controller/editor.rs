use std::{
    io::{self, Read, Write},
    mem,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use mxc_sdk::v1::{self, SpawnExtendedOptions, SpawnStdio, WaitResult};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Console::{
            CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
            GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, STD_INPUT_HANDLE,
            STD_OUTPUT_HANDLE, SetConsoleMode,
        },
        LibraryLoader::{
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            SetDefaultDllDirectories,
        },
        SystemInformation::GetSystemDirectoryW,
        Threading::WaitForSingleObject,
    },
};

use crate::{AppResult, paths, policy};

const RELAY: &str = "MXC_EDIT_CONSOLE_RELAY";
const TICK: Duration = Duration::from_millis(32);

pub fn open(root: &Path, writable: bool, references: &[PathBuf], relative: &Path) -> AppResult<()> {
    system_edit()?;
    let name = relative.to_str().ok_or("Invalid Unicode editor path.")?;
    paths::artifact(root, name, writable)?;
    let console = ConsoleMode::new()?;
    let size = console.size();
    // The PTY library also looks for an optional DLL alongside the application.
    // Restrict this process to the trusted deployment and Windows system directories.
    if unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let pty = native_pty_system().openpty(size)?;
    let reader = pty.master.try_clone_reader()?;
    let mut writer = pty.master.take_writer()?;
    // This private full-screen terminal starts at row 1, column 1.
    writer.write_all(b"\x1b[1;1R")?;
    let mut command = CommandBuilder::new(std::env::current_exe()?);
    command.arg("--workspace");
    command.arg(root);
    command.args(["--access", if writable { "rw" } else { "ro" }]);
    for reference in references {
        command.arg("--readonly");
        command.arg(reference);
    }
    command.args(["--editor-child", name]);
    command.env(RELAY, "1");
    let mut child = pty.slave.spawn_command(command)?;
    drop(pty.slave);

    let stop = Arc::new(AtomicBool::new(false));
    let read_console = console.input as usize;
    let input_stop = Arc::clone(&stop);
    let input = thread::spawn(move || relay_input(read_console as HANDLE, writer, &input_stop));
    let output = thread::spawn(move || relay_output(reader, io::stdout().lock()));

    let result = (|| -> AppResult<_> {
        let mut previous_size = size;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if input.is_finished() || output.is_finished() {
                return Err("Microsoft Edit's terminal connection closed.".into());
            }
            let current_size = console.size();
            if previous_size != current_size {
                pty.master.resize(current_size)?;
                previous_size = current_size;
            }
            thread::sleep(TICK);
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    stop.store(true, Ordering::Release);
    drop(pty.master);
    let _ = input.join();
    let output = output
        .join()
        .map_err(|_| "Microsoft Edit output relay stopped.")?;
    let status = result?;
    output?;
    drop(console);
    if status.success() {
        Ok(())
    } else {
        Err(format!("Microsoft Edit ended with {status}.").into())
    }
}

pub fn run_in_container(
    root: &Path,
    writable: bool,
    references: &[PathBuf],
    name: &str,
) -> AppResult<ExitCode> {
    if std::env::var(RELAY).as_deref() != Ok("1") {
        return Err("Open Microsoft Edit using edit <path> in an interactive workspace.".into());
    }
    let editor = system_edit()?;
    let target = paths::artifact(root, name, writable)?;
    let parent = target
        .parent()
        .ok_or("Expected a file inside the workspace.")?;
    paths::directory(parent)?;
    if target.is_dir() {
        return Err("Provide a file path for Microsoft Edit.".into());
    }
    let mut request = policy::build(&editor, root, writable, references)?;
    request.command = format!("\"{}\" \"{}\"", editor.display(), target.display());
    request.working_directory = Some(
        parent
            .to_str()
            .ok_or("Invalid editor working directory.")?
            .into(),
    );
    request.timeout_ms = Some(0);
    let mut options = SpawnExtendedOptions::default();
    options.stdio = SpawnStdio::Inherit;
    let mut process =
        v1::spawn_with_extended_options(request, options).map_err(|error| format!("{error:?}"))?;
    match process
        .wait_detailed()
        .map_err(|error| format!("{error:?}"))?
    {
        WaitResult::Exited(0) => Ok(ExitCode::SUCCESS),
        WaitResult::Exited(code) => {
            Err(format!("Contained Microsoft Edit exited with {code:#x}.").into())
        }
        WaitResult::TimedOut => Err("Contained Microsoft Edit timed out.".into()),
    }
}

fn system_edit() -> AppResult<PathBuf> {
    let mut system = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 || len >= system.len() {
        return Err("Unable to locate the Windows system directory.".into());
    }
    let executable = PathBuf::from(String::from_utf16(&system[..len])?).join("edit.exe");
    if !executable.is_file() {
        return Err("Windows Microsoft Edit (System32\\edit.exe) is unavailable.".into());
    }
    Ok(executable)
}

struct ConsoleMode {
    input: HANDLE,
    output: HANDLE,
    input_mode: u32,
    output_mode: u32,
}

impl ConsoleMode {
    fn new() -> AppResult<Self> {
        let (input, output) = unsafe {
            (
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            )
        };
        let (mut input_mode, mut output_mode) = (0, 0);
        if unsafe {
            GetConsoleMode(input, &mut input_mode) == 0
                || GetConsoleMode(output, &mut output_mode) == 0
        } {
            return Err("Microsoft Edit needs an interactive Windows terminal.".into());
        }
        let console = Self {
            input,
            output,
            input_mode,
            output_mode,
        };
        if unsafe {
            SetConsoleMode(input, 0) == 0
                || SetConsoleMode(
                    output,
                    output_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                ) == 0
        } {
            return Err(io::Error::last_os_error().into());
        }
        Ok(console)
    }

    fn size(&self) -> PtySize {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { mem::zeroed() };
        if unsafe { GetConsoleScreenBufferInfo(self.output, &mut info) } == 0 {
            return PtySize::default();
        }
        PtySize {
            rows: (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as u16,
            cols: (info.srWindow.Right - info.srWindow.Left + 1).max(1) as u16,
            ..PtySize::default()
        }
    }
}

impl Drop for ConsoleMode {
    fn drop(&mut self) {
        unsafe {
            SetConsoleMode(self.input, self.input_mode);
            SetConsoleMode(self.output, self.output_mode);
        }
    }
}

fn relay_input(handle: HANDLE, mut output: impl Write, stop: &AtomicBool) -> io::Result<()> {
    let mut buffer = [INPUT_RECORD::default(); 64];
    let mut encoded = Vec::new();
    while !stop.load(Ordering::Acquire) {
        match unsafe { WaitForSingleObject(handle, TICK.as_millis() as u32) } {
            WAIT_TIMEOUT => continue,
            WAIT_OBJECT_0 if stop.load(Ordering::Acquire) => break,
            WAIT_OBJECT_0 => {}
            _ => return Err(io::Error::last_os_error()),
        }
        let mut count = 0;
        if unsafe {
            ReadConsoleInputW(handle, buffer.as_mut_ptr(), buffer.len() as u32, &mut count)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if count == 0 {
            break;
        }
        encoded.clear();
        for event in &buffer[..count as usize] {
            if u32::from(event.EventType) != KEY_EVENT {
                continue;
            }
            let key = unsafe { event.Event.KeyEvent };
            let unicode = unsafe { key.uChar.UnicodeChar };
            // ConPTY Win32 input mode carries the original key event fields.
            write!(
                encoded,
                "\x1b[{};{};{};{};{};{}_",
                key.wVirtualKeyCode,
                key.wVirtualScanCode,
                unicode,
                u8::from(key.bKeyDown != 0),
                key.dwControlKeyState,
                key.wRepeatCount
            )?;
        }
        output.write_all(&encoded)?;
    }
    Ok(())
}

fn relay_output(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut buffer = [0u8; 4096];
    let mut display = Vec::with_capacity(buffer.len() + 3);
    let mut filter = TerminalOutput::Text;
    loop {
        let count = match input.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
            result => result?,
        };
        if count == 0 {
            return Ok(());
        }
        for &byte in &buffer[..count] {
            filter.consume(byte, &mut display);
        }
        // A pipe read can end between bytes of a UTF-8 character.
        let mut index = 0;
        let length = loop {
            match std::str::from_utf8(&display[index..]) {
                Ok(_) => break display.len(),
                Err(error) => {
                    index += error.valid_up_to();
                    match error.error_len() {
                        Some(invalid) => index += invalid,
                        None => break index,
                    }
                }
            }
        };
        output.write_all(String::from_utf8_lossy(&display[..length]).as_bytes())?;
        output.flush()?;
        display.drain(..length);
    }
}

enum TerminalOutput {
    Text,
    Escape,
    Csi,
    CursorQuery,
    C1Prefix,
    ControlString { osc: bool, previous: u8 },
}

impl TerminalOutput {
    fn consume(&mut self, byte: u8, output: &mut Vec<u8>) {
        if let Self::ControlString { osc, previous } = self {
            if (*osc && byte == 0x07)
                || matches!(byte, 0x18 | 0x1a)
                || matches!((*previous, byte), (0x1b, b'\\') | (0xc2, 0x9c))
            {
                *self = Self::Text;
            } else {
                *previous = byte;
            }
            return;
        }
        match (&*self, byte) {
            (Self::Escape, b'[') => {
                *self = Self::Csi;
                return;
            }
            (Self::Csi, b'6') => {
                *self = Self::CursorQuery;
                return;
            }
            (Self::CursorQuery, b'n') => {
                *self = Self::Text;
                return;
            }
            _ => {}
        }
        let introducer = match (&*self, byte) {
            (Self::Escape, b']') | (Self::C1Prefix, 0x9d) => Some(true),
            (Self::Escape, b'P' | b'X' | b'^' | b'_')
            | (Self::C1Prefix, 0x90 | 0x98 | 0x9e | 0x9f) => Some(false),
            _ => None,
        };
        if let Some(osc) = introducer {
            *self = Self::ControlString { osc, previous: 0 };
            return;
        }
        match self {
            Self::Escape => output.push(0x1b),
            Self::Csi => output.extend_from_slice(b"\x1b["),
            Self::CursorQuery => output.extend_from_slice(b"\x1b[6"),
            Self::C1Prefix => output.push(0xc2),
            _ => {}
        }
        *self = match byte {
            0x1b => Self::Escape,
            0xc2 => Self::C1Prefix,
            _ => {
                output.push(byte);
                Self::Text
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_relay_keeps_rendering_and_drops_clipboard_sequences() {
        let mut rendered = Vec::new();
        let mut state = TerminalOutput::Text;
        for chunk in [
            b"A\x1b[31m\x1b]52;".as_slice(),
            b"c;dGVzdA==\x07B",
            b"\xc2",
            b"\x9d52;c;dGVzdA==\xc2\x9cC",
        ] {
            for byte in chunk {
                state.consume(*byte, &mut rendered);
            }
        }
        assert_eq!(rendered, b"A\x1b[31mBC");
    }
}
