# MXC Shell

**English** · [繁體中文](README.md)

MXC Shell provides an interactive file workspace and a one-shot CLI for Windows. The Rust controller applies a Microsoft MXC ProcessContainer policy and starts an isolated worker for each file operation.

## Quick start

MXC Shell requires Windows 11 x64 with MXC Process Isolation (PSEC). Extract the Windows x64 ZIP and keep `mxcshell.exe` and `artifact-worker.exe` in the same directory. [Download the latest release](https://github.com/Jeff-dr-Tsai/mxcshell/releases/latest) · [Supported Windows builds](https://github.com/microsoft/mxc/blob/main/docs/backends/process-container/os-version-support.md)

In PowerShell, change to the directory containing the executables. Enter the absolute path of an existing local workspace when prompted, for example `D:\Projects\Docs`. The examples below use the same `$workspace` variable.

```powershell
$workspace = Read-Host 'Enter the absolute path to an existing workspace'
.\mxcshell.exe --workspace $workspace --access ro --probe
.\mxcshell.exe open --workspace $workspace --access rw
```

## Interactive workspace

The prompt shows the current directory and access mode. Choose `--access ro` for read-only access or `--access rw` to allow writes. Use `help` to list commands and `exit` to close the workspace.

```text
Docs:/ [RW]> ls
Docs:/ [RW]> cd notes
Docs:/notes [RW]> write "first draft.md" "# MXC artifact"
Docs:/notes [RW]> read "first draft.md"
Docs:/notes [RW]> cd /
Docs:/ [RW]> exit
```

Use `cd ..` to move to the parent directory within the workspace and `cd /` to return to its root. `write` accepts one line in the interactive prompt. To read from a `--readonly` reference directory, use `read-reference <index> <path>`.

### Verify Worker startup

`open --verify-worker` starts an isolated Worker under the selected workspace policy before showing the prompt. Verification requires a matching reply to a challenge, a successful Worker exit, and no SDK warnings. If startup or verification fails, MXC Shell exits with an error.

```powershell
.\mxcshell.exe open --verify-worker --workspace $workspace --access ro
```

Local launchers such as Shared Terminal can pass `--ready-pipe` and `--ready-context` together with `open --verify-worker` to receive a readiness notification after verification succeeds. When upgrading, deploy both executables from the same build.

### Microsoft Edit

Use `edit <path>` to open a text file in the built-in Microsoft Edit in the same terminal. The editor runs in a separate ProcessContainer with the same workspace policy. Use Ctrl+S to save and Ctrl+Q to return to MXC Shell. Clipboard output is filtered, and read-only sessions restrict writes.

This feature requires a Windows console with interactive input and output and the built-in `edit.exe` in the Windows system directory. [Microsoft Edit documentation](https://learn.microsoft.com/en-us/windows/edit/)

## One-shot CLI

Specify an existing local directory with `--workspace`. You can add multiple `--readonly` reference directories. `read-reference` indexes start at 1 in the order you pass the references.

```powershell
.\mxcshell.exe --workspace $workspace --access ro list
.\mxcshell.exe --workspace $workspace --access ro read 'sample.md'
.\mxcshell.exe --workspace $workspace --access rw write 'result.md' '# MXC artifact'

$reference = Read-Host 'Enter the absolute path to an existing reference directory'
.\mxcshell.exe --workspace $workspace --access rw --readonly $reference read-reference 1 'reference.md'
```

`write` creates a new file in an existing parent directory and accepts up to 24,000 UTF-8 bytes. `list` supports up to 256 entries. Workspace and reference paths must be absolute local drive paths. Use separate directory trees for the workspace and its references. Keep the trusted deployment directory outside any writable workspace. MXC Shell rejects paths containing reparse points.

### Read large text files

`read` and `read-reference` return up to 24,000 UTF-8 bytes per page. A complete first page is returned as a string in `reply.result.read`. Paged results use `reply.result.read_page` with `text`, `offset`, and `next_offset`. Page boundaries follow UTF-8 character boundaries and `next_offset: null` means the end of the file.

```powershell
.\mxcshell.exe --workspace $workspace --access ro read 'report.md'
.\mxcshell.exe --workspace $workspace --access ro read --offset 24000 'report.md'
```

Use the actual `next_offset` from the previous response. The interactive `read --offset <byte> <path>` command supports the same paging. Start from the first page again if the file changes.

### Output and exit codes

File operations return JSON with the Worker response, SDK outcome, and timing measurements. `--probe` reports policy compatibility. Running a Worker in your Windows login session confirms whether it can start.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Argument, I/O, or SDK error |
| 2 | No command-line arguments |
| 3 | Probe did not select an available BaseContainer |
| 4 | Worker rejected the operation or failed to execute it |
| 5 | One or more self-test checks did not pass |

## ProcessContainer policy example

MXC Shell builds a policy from `--workspace`, `--access`, `--readonly`, and the actual Worker path. The example uses illustrative paths under `C:\Users\ExampleUser`. To pass the JSON directly to MXC tooling, replace those paths with your own existing absolute paths. Set `process.cwd` to the workspace and `process.commandLine` to the same Worker executable listed in `readonlyPaths`. [Example policy](policies/examples/processcontainer.json)

## Build from source

Use a supported Windows 11 x64 environment with PowerShell 7, Rust 1.93 or later, MSVC, and the Windows SDK. The build is locked to Microsoft `mxc-sdk` 1.2.0 and uses its Rust V1 API.

From the repository root, run the build script and then change to the output directory to use the examples above.

```powershell
pwsh -NoProfile -File .\scripts\build.ps1
Set-Location .\dist
.\mxcshell.exe --help
```

The build script checks for the project-local toolchain before looking for Cargo on `PATH`. The first build fetches dependencies from crates.io. Pass `-Offline` once the dependencies are cached.

## Self-test

Run the acceptance checks from a Windows session with native PSEC access using a non-administrator account.

```powershell
.\mxcshell.exe --self-test
```

Each run creates a separate fixture directory under `.artifacts\fixtures\mxcshell-*` relative to the current directory. It saves synthetic files, `acceptance.json`, and Worker output. The external connectivity check defaults to TCP port 443 at `1.1.1.1`. You can supply another public IPv4 address with a known listener on that port. The test checks host connectivity before testing the isolated Worker.

## License

MXC Shell is provided as is under the MIT License. The Windows x64 ZIP includes third-party license notices. [MIT License](LICENSE)
