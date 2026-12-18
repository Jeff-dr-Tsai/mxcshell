use std::{
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use mxc_artifact_workspace::{Operation, Outcome, REQUEST_LIMIT, TEXT_LIMIT};
use mxc_sdk::v1::ContainerRequest;

use crate::{AppResult, editor, paths, reference, runner};

pub const COMMANDS: &str = "pwd  Show the current directory
ls   List files in the current directory
cd <directory>  Enter a workspace directory; cd / returns to the workspace root
read [--offset <byte>] <path>  Read a UTF-8 text page
write <path> <text>  Create a text file; quote paths containing spaces
edit <path>  Open Microsoft Edit in the isolated workspace
read-reference <index> [--offset <byte>] <path>  Read a text page from a read-only reference
help  Show commands
exit  Close this workspace";

struct WorkspaceTerminal<'a> {
    request: ContainerRequest,
    root: &'a Path,
    references: &'a [PathBuf],
    writable: bool,
    current: PathBuf,
}

pub fn run(
    request: ContainerRequest,
    root: &Path,
    writable: bool,
    references: &[PathBuf],
) -> AppResult<ExitCode> {
    let mut terminal = WorkspaceTerminal {
        request,
        root,
        references,
        writable,
        current: PathBuf::new(),
    };
    let name = root
        .file_name()
        .ok_or("Expected a workspace directory.")?
        .to_string_lossy();
    let access = if writable { "RW" } else { "RO" };
    let mut input = io::stdin().lock();
    let mut line = String::new();
    loop {
        let relative = terminal.current.to_string_lossy().replace('\\', "/");
        print!("{name}:/{relative} [{access}]> ");
        io::stdout().flush()?;
        line.clear();
        let size = (&mut input).take(REQUEST_LIMIT + 1).read_line(&mut line)? as u64;
        if size == 0 || line.trim() == "exit" {
            println!();
            return Ok(ExitCode::SUCCESS);
        }
        if size > REQUEST_LIMIT {
            return Err("Terminal input exceeds the request size limit.".into());
        }
        if let Err(error) = terminal.execute(line.trim()) {
            eprintln!("Error: {}", printable(&error.to_string()));
        }
    }
}

impl WorkspaceTerminal<'_> {
    fn execute(&mut self, line: &str) -> AppResult<()> {
        let (command, args) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(command, args)| (command, args.trim_start()));
        let operation = match (command, args) {
            ("", "") => return Ok(()),
            ("help", "") => {
                println!("{COMMANDS}");
                return Ok(());
            }
            ("pwd", "") => {
                println!("{}", self.root.join(&self.current).display());
                return Ok(());
            }
            ("cd", path) => {
                let relative = if path == "/" {
                    PathBuf::new()
                } else {
                    paths::workspace_relative(&self.current, unquote(path))?
                };
                let directory = paths::directory(&self.root.join(&relative))?;
                if !paths::nested(self.root, &directory) {
                    return Err("Directory is outside the authorized workspace.".into());
                }
                self.current = relative;
                return Ok(());
            }
            ("ls", "") => Operation::List {
                directory: paths::directory(&self.root.join(&self.current))?,
            },
            ("read", args) => {
                let (offset, path) = read_arguments(args)?;
                Operation::Read {
                    path: self.artifact(path, false)?,
                    offset,
                }
            }
            ("edit", path) => {
                let relative = paths::workspace_relative(&self.current, unquote(path))?;
                editor::open(self.root, self.writable, self.references, &relative)?;
                println!("Microsoft Edit closed.");
                return Ok(());
            }
            ("write", _) if !self.writable => return Err("This workspace is read-only.".into()),
            ("write", args) => {
                let (path, text) = first_argument(args)?;
                if text.is_empty() {
                    return Err("Use write <path> <text>.".into());
                }
                let text = unquote(text);
                if text.len() > TEXT_LIMIT {
                    return Err("Text size exceeds 24,000 UTF-8 bytes. Use edit <path> to enter a larger document.".into());
                }
                Operation::Write {
                    path: self.artifact(path, true)?,
                    text: text.into(),
                }
            }
            ("read-reference", args) => {
                let (index, args) = first_argument(args)?;
                let (offset, path) = read_arguments(args)?;
                Operation::Read {
                    path: paths::artifact(reference(self.references, index)?, path, false)?,
                    offset,
                }
            }
            _ => {
                return Err(
                    "Unknown or incomplete command. Enter help for the command list.".into(),
                );
            }
        };
        self.run_operation(&operation)
    }

    fn artifact(&self, path: &str, create: bool) -> AppResult<PathBuf> {
        let relative = paths::workspace_relative(&self.current, path)?;
        paths::artifact(
            self.root,
            relative.to_str().ok_or("Invalid Unicode artifact path.")?,
            create,
        )
    }

    fn run_operation(&self, operation: &Operation) -> AppResult<()> {
        for root in std::iter::once(self.root).chain(self.references.iter().map(PathBuf::as_path)) {
            paths::directory(root)?;
        }
        let result = runner::run(self.request.clone(), operation)?;
        match result.reply.map(|reply| reply.result) {
            Some(Outcome::Listed(names)) => {
                for name in names {
                    println!("{}", printable(&name));
                }
            }
            Some(Outcome::Read(text)) => println!("{}", printable(&text)),
            Some(Outcome::ReadPage {
                text, next_offset, ..
            }) => {
                println!("{}", printable(&text));
                if let Some(offset) = next_offset {
                    println!("Next page: add --offset {offset} before the path.");
                }
            }
            Some(Outcome::Created) => println!("Created."),
            Some(Outcome::Denied { .. }) => {
                return Err("Access denied by the contained file operation.".into());
            }
            Some(Outcome::Error { message, .. }) => return Err(message.into()),
            _ => {
                return Err(format!(
                    "Worker returned no file result (exit {:?}, timeout {}). {}",
                    result.exit_code, result.timed_out, result.stderr
                )
                .into());
            }
        }
        Ok(())
    }
}

fn read_arguments(input: &str) -> AppResult<(u64, &str)> {
    if let Some(("--offset", tail)) = input.split_once(char::is_whitespace) {
        let (offset, path) = first_argument(tail.trim_start())?;
        return Ok((offset.parse()?, unquote(path)));
    }
    Ok((0, unquote(input)))
}

fn first_argument(input: &str) -> AppResult<(&str, &str)> {
    if let Some(quoted) = input.strip_prefix('"') {
        let (value, rest) = quoted.split_once('"').ok_or("Close the quoted path.")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return Err("Add a space after the quoted path.".into());
        }
        return Ok((value, rest.trim_start()));
    }
    Ok(input
        .split_once(char::is_whitespace)
        .map_or((input, ""), |(value, rest)| (value, rest.trim_start())))
}

fn unquote(input: &str) -> &str {
    input
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(input)
}

fn printable(input: &str) -> String {
    let mut output = String::new();
    for character in input.replace("\r\n", "\n").chars() {
        if character.is_control() && !matches!(character, '\n' | '\t') {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_arguments_accept_spaces_and_literal_text() {
        let (path, text) = first_argument("\"my notes.md\" \"# My notes\"").unwrap();
        assert_eq!(path, "my notes.md");
        assert_eq!(unquote(text), "# My notes");
    }

    #[test]
    fn artifact_display_escapes_terminal_control_characters() {
        assert_eq!(printable("notes\r\ntext\x1b[2J"), "notes\ntext\\u{1b}[2J");
    }
}
