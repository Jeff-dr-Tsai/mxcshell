#![cfg(windows)]

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn open(executable: &Path, workspace: &Path, access: &str, verify: bool) -> Output {
    let mut command = Command::new(executable);
    command.arg("open");
    if verify {
        command.arg("--verify-worker");
    }
    let mut child = command
        .arg("--workspace")
        .arg(workspace)
        .args(["--access", access])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn synthetic MXCShell");
    child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
    child
        .wait_with_output()
        .expect("wait for synthetic MXCShell")
}

#[test]
#[ignore = "requires Windows PSEC and an isolated synthetic workspace"]
fn startup_requires_a_working_isolated_worker() {
    let executable = Path::new(env!("CARGO_BIN_EXE_mxcshell"));
    let worker = Path::new(env!("CARGO_BIN_EXE_artifact-worker"));
    assert_eq!(executable.parent(), worker.parent());
    assert!(worker.is_file());
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let broken_deployment = temp.path().join("broken-deployment");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&broken_deployment).unwrap();

    for access in ["ro", "rw"] {
        for verify in [false, true] {
            let output = open(executable, &workspace, access, verify);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout)
                    .contains(&format!("[{}]>", access.to_uppercase()))
            );
            assert_eq!(fs::read_dir(&workspace).unwrap().count(), 0);
        }
    }

    let broken_controller = broken_deployment.join("mxcshell.exe");
    fs::copy(executable, &broken_controller).unwrap();
    fs::write(
        broken_deployment.join("artifact-worker.exe"),
        b"invalid executable",
    )
    .unwrap();
    let default_output = open(&broken_controller, &workspace, "ro", false);
    assert!(default_output.status.success());
    assert!(String::from_utf8_lossy(&default_output.stdout).contains("[RO]>"));
    let output = open(&broken_controller, &workspace, "ro", true);
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("[RO]>"));
    assert!(!output.stderr.is_empty());
    assert_eq!(fs::read_dir(&workspace).unwrap().count(), 0);
}
