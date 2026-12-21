mod checks;
mod editor;
mod host;
mod paths;
mod policy;
mod ready;
mod runner;
mod terminal;

use std::{
    error::Error,
    path::{Path, PathBuf},
    process::ExitCode,
};

use mxc_artifact_workspace::{Operation, Outcome, TEXT_LIMIT};
use mxc_sdk::v1;

type AppResult<T> = Result<T, Box<dyn Error>>;

const USAGE: &str =
    "mxcshell --workspace <directory> --access <ro|rw> [--readonly <directory>]... [command]
Commands: list | read [--offset <byte>] <path> | write <path> <text>
          read-reference <1-based index> [--offset <byte>] <path> | --probe
mxcshell open [--verify-worker] [--ready-pipe <pipe> --ready-context <hex>] --workspace <directory> --access <ro|rw> [--readonly <directory>]...
mxcshell --self-test [public IPv4 address]";

fn main() -> ExitCode {
    let startup_ms = host::startup_ms();
    match execute(startup_ms) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn execute(startup_ms: Option<f64>) -> AppResult<ExitCode> {
    let args = std::env::args_os()
        .skip(1)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| "Expected Unicode command arguments.")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(args.as_slice(), [] | ["--help"]) {
        println!("{USAGE}");
        return Ok(if args.is_empty() {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        });
    }
    if matches!(args.as_slice(), ["open", "--help"]) {
        println!("{USAGE}\n\n{}", terminal::COMMANDS);
        return Ok(ExitCode::SUCCESS);
    }
    let worker = paths::canonical(&std::env::current_exe()?.with_file_name("artifact-worker.exe"))?;
    if let ["--self-test", tail @ ..] = args.as_slice() {
        let endpoint = match tail {
            [] => [1, 1, 1, 1].into(),
            [address] => address.parse()?,
            _ => return Err(USAGE.into()),
        };
        return checks::run(&worker, endpoint, startup_ms);
    }

    let (interactive, options) = match args.as_slice() {
        ["open", tail @ ..] => (true, tail),
        options => (false, options),
    };
    let (workspace, writable, refs, verify_worker, ready_channel, command) =
        parse_options(options)?;
    if verify_worker && !interactive {
        return Err("--verify-worker is only available with open.".into());
    }
    if ready_channel.is_some() && (!interactive || !verify_worker) {
        return Err("A readiness channel requires open --verify-worker.".into());
    }
    let deployment = worker
        .parent()
        .ok_or("Worker executable has no deployment directory.")?;
    if writable && paths::nested(&workspace, deployment) {
        return Err(
            "A writable workspace must exclude the trusted Controller and Worker deployment."
                .into(),
        );
    }
    if refs.iter().any(|reference| {
        paths::nested(&workspace, reference) || paths::nested(reference, &workspace)
    }) {
        return Err(
            "Keep read-only references and the primary workspace in separate directory trees."
                .into(),
        );
    }
    let request = policy::build(&worker, &workspace, writable, &refs)?;
    if interactive {
        if !command.is_empty() {
            return Err(USAGE.into());
        }
        if verify_worker {
            // Optional local preflight; the normal standalone open behavior is
            // unchanged. Terminal output is not an external readiness channel.
            runner::verify_worker_health(request.clone())?;
            if let Some((pipe, context)) = ready_channel {
                ready::report(pipe, context, &workspace, writable, &refs)?;
            }
        }
        return terminal::run(request, &workspace, writable, &refs);
    }
    if let ["--editor-child", name] = command {
        return editor::run_in_container(&workspace, writable, &refs, name);
    }

    let operation = match command {
        ["--probe"] => {
            let probe = v1::probe(Some(&request)).map_err(|error| format!("{error:?}"))?;
            println!("{probe:#?}");
            return Ok(
                if probe.tier == Some("base-container") && probe.error.is_none() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(3)
                },
            );
        }
        [] | ["list"] => Operation::List {
            directory: workspace,
        },
        ["read", tail @ ..] => read_operation(&workspace, tail)?,
        ["write", name, text] if text.len() <= TEXT_LIMIT => Operation::Write {
            path: paths::artifact(&workspace, name, true)?,
            text: (*text).into(),
        },
        ["read-reference", index, tail @ ..] => {
            let root = reference(&refs, index)?;
            read_operation(root, tail)?
        }
        _ => return Err(USAGE.into()),
    };
    let result = runner::run(request, &operation)?;
    let ok = result.reply.as_ref().is_some_and(|reply| {
        matches!(
            reply.result,
            Outcome::Listed(_) | Outcome::Read(_) | Outcome::ReadPage { .. } | Outcome::Created
        )
    });
    println!("{}", serde_json::to_string(&result)?);
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    })
}

fn read_operation(root: &Path, args: &[&str]) -> AppResult<Operation> {
    let (offset, name) = match args {
        [name] => (0, *name),
        ["--offset", offset, name] => (offset.parse()?, *name),
        _ => return Err("Use read [--offset <byte>] <path>.".into()),
    };
    Ok(Operation::Read {
        path: paths::artifact(root, name, false)?,
        offset,
    })
}

fn reference<'a>(references: &'a [PathBuf], index: &str) -> AppResult<&'a Path> {
    let index = index
        .parse::<usize>()?
        .checked_sub(1)
        .ok_or("Reference indexes start at 1.")?;
    Ok(references
        .get(index)
        .ok_or("Read-only reference index is out of range.")?)
}

type ParsedOptions<'a> = (
    PathBuf,
    bool,
    Vec<PathBuf>,
    bool,
    Option<(&'a str, &'a str)>,
    &'a [&'a str],
);

fn parse_options<'a>(args: &'a [&str]) -> AppResult<ParsedOptions<'a>> {
    let mut rest = args;
    let mut workspace = None;
    let mut writable = None;
    let mut refs = Vec::new();
    let mut verify_worker = false;
    let mut ready_pipe = None;
    let mut ready_context = None;
    loop {
        rest = match rest {
            ["--workspace", path, tail @ ..] if workspace.is_none() => {
                workspace = Some(paths::directory(Path::new(path))?);
                tail
            }
            ["--access", access, tail @ ..] if writable.is_none() => {
                writable = Some(match *access {
                    "ro" => false,
                    "rw" => true,
                    _ => return Err("Use --access ro or --access rw.".into()),
                });
                tail
            }
            ["--readonly", path, tail @ ..] => {
                let path = paths::directory(Path::new(path))?;
                if !refs.contains(&path) {
                    refs.push(path);
                }
                tail
            }
            ["--verify-worker", tail @ ..] if !verify_worker => {
                verify_worker = true;
                tail
            }
            ["--ready-pipe", value, tail @ ..] if ready_pipe.is_none() => {
                ready_pipe = Some(*value);
                tail
            }
            ["--ready-context", value, tail @ ..] if ready_context.is_none() => {
                ready_context = Some(*value);
                tail
            }
            _ => break,
        };
    }
    let ready_channel = match (ready_pipe, ready_context) {
        (None, None) => None,
        (Some(pipe), Some(context)) => {
            ready::validate(pipe, context)?;
            Some((pipe, context))
        }
        _ => return Err("Both readiness pipe and context are required.".into()),
    };
    Ok((
        workspace.ok_or(USAGE)?,
        writable.ok_or(USAGE)?,
        refs,
        verify_worker,
        ready_channel,
        rest,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_preflight_is_opt_in_and_accepts_option_ordering() {
        let workspace = tempfile::tempdir().unwrap();
        let value = workspace.path().to_str().unwrap();
        let plain = ["--workspace", value, "--access", "ro"];
        let checked = ["--workspace", value, "--verify-worker", "--access", "ro"];
        let (_, _, _, verify, _, rest) = parse_options(&plain).unwrap();
        assert!(!verify);
        assert!(rest.is_empty());
        let (_, _, _, verify, _, rest) = parse_options(&checked).unwrap();
        assert!(verify);
        assert!(rest.is_empty());
    }

    #[test]
    fn readiness_channel_requires_both_valid_fields() {
        let workspace = tempfile::tempdir().unwrap();
        let value = workspace.path().to_str().unwrap();
        let pipe = format!(r"\\.\pipe\mxcshell-ready-{}", "a".repeat(32));
        let context = "b".repeat(64);
        let args = [
            "--workspace",
            value,
            "--access",
            "ro",
            "--verify-worker",
            "--ready-pipe",
            &pipe,
            "--ready-context",
            &context,
        ];
        let (_, _, _, verify, ready, rest) = parse_options(&args).unwrap();
        assert!(verify);
        assert_eq!(ready, Some((pipe.as_str(), context.as_str())));
        assert!(rest.is_empty());
        assert!(
            parse_options(&[
                "--workspace",
                value,
                "--access",
                "ro",
                "--ready-pipe",
                &pipe
            ])
            .is_err()
        );
        assert!(
            parse_options(&[
                "--workspace",
                value,
                "--access",
                "ro",
                "--ready-pipe",
                &pipe,
                "--ready-context",
                "invalid"
            ])
            .is_err()
        );
    }
}
