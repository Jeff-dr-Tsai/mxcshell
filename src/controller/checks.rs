use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use mxc_artifact_workspace::{Operation, Outcome};
use mxc_sdk::v1::{self, ContainerRequest};
use serde::Serialize;
use serde_json::json;

use crate::{
    AppResult, paths, policy,
    runner::{self, Run},
};

#[derive(Serialize)]
struct Check {
    id: String,
    status: &'static str,
    evidence: String,
}

impl Check {
    fn new(id: u8, status: &'static str, evidence: impl Into<String>) -> Self {
        Self {
            id: format!("MXC-{id:02}"),
            status,
            evidence: evidence.into(),
        }
    }

    fn expect(id: u8, pass: bool, evidence: impl Into<String>) -> Self {
        Self::new(id, if pass { "PASS" } else { "FAIL" }, evidence)
    }
}

pub fn run(worker: &Path, external: Ipv4Addr, startup_ms: Option<f64>) -> AppResult<ExitCode> {
    if external.is_unspecified()
        || external.is_loopback()
        || external.is_private()
        || external.is_link_local()
        || external.is_multicast()
        || external.is_broadcast()
    {
        return Err("Choose a public IPv4 address with a known TCP/443 listener.".into());
    }
    let path = std::env::current_dir()?.join(".artifacts").join("fixtures");
    fs::create_dir_all(&path)?;
    let fixture = tempfile::Builder::new()
        .prefix("mxcshell-")
        .tempdir_in(path)?
        .keep();
    let fixture = paths::canonical(&fixture)?;
    let a = fixture.join("workspace-a");
    let b = fixture.join("workspace-b");
    let reference = fixture.join("readonly-reference");
    let protected = fixture.join("protected-fixture");
    for directory in [&a, &b, &reference, &protected] {
        fs::create_dir(directory)?;
    }
    fs::write(a.join("sample.md"), "workspace A")?;
    fs::write(b.join("sample.md"), "workspace B")?;
    fs::write(reference.join("reference.md"), "reference fixture")?;
    fs::write(protected.join("sentinel.txt"), "protected fixture")?;

    let rw = policy::build(worker, &a, true, std::slice::from_ref(&reference))?;
    let cold = read(&rw, a.join("sample.md"));
    let probe = v1::probe(Some(&rw));
    let mut results = vec![match &probe {
        Ok(value) if value.tier == Some("base-container") && value.error.is_none() => {
            Check::expect(1, true, format!("{value:?}"))
        }
        Ok(value) => Check::new(1, "UNSUPPORTED", format!("{value:?}")),
        Err(error) => Check::expect(1, false, format!("{error:?}")),
    }];
    let started = cold.as_ref().is_ok_and(|run| run.exit_code == Some(0));
    results.push(Check::expect(2, started, evidence(&cold)));
    if !started {
        results.extend((3..=21).map(|id| Check::new(id, "NOT TESTED", "Worker startup failed.")));
        return finish(results, &fixture, startup_ms, cold, Vec::new());
    }

    let warm: Vec<_> = (0..5).map(|_| read(&rw, a.join("sample.md"))).collect();
    results.push(check_result(3, &cold, &Outcome::Read("workspace A".into())));
    let artifact = a.join("artifact.md");
    let created = write(&rw, artifact.clone());
    results.push(check_result(4, &created, &Outcome::Created));
    results.push(check_result(
        5,
        &read(&rw, protected.join("sentinel.txt")),
        &Outcome::Denied { code: Some(5) },
    ));
    let ungranted = protected.join("unauthorized.md");
    let denied = write(&rw, ungranted.clone());
    results.push(Check::expect(
        6,
        is_denied(&denied) && !ungranted.exists(),
        evidence(&denied),
    ));

    let ro = policy::build(worker, &a, false, &[])?;
    results.push(check_result(
        7,
        &read(&ro, a.join("sample.md")),
        &Outcome::Read("workspace A".into()),
    ));
    let ro_file = a.join("readonly-write.md");
    let denied = write(&ro, ro_file.clone());
    results.push(Check::expect(
        8,
        is_denied(&denied) && !ro_file.exists(),
        evidence(&denied),
    ));

    results.push(network(9, &rw, SocketAddr::from((external, 443))));
    results.push(loopback(&rw)?);
    let stored = fs::read_to_string(&artifact).ok();
    results.push(Check::expect(
        11,
        stored.as_deref() == Some("synthetic artifact") && exited(&created),
        format!(
            "host content verified after Worker exit: {}",
            stored.as_deref() == Some("synthetic artifact")
        ),
    ));

    let switched = policy::build(worker, &b, true, &[])?;
    results.push(check_result(
        12,
        &read(&switched, b.join("sample.md")),
        &Outcome::Read("workspace B".into()),
    ));
    let old = read(&switched, a.join("sample.md"));
    results.push(Check::expect(13, is_denied(&old), evidence(&old)));

    let reference_read = read(&rw, reference.join("reference.md"));
    let ref_file = reference.join("readonly-write.md");
    let reference_write = write(&rw, ref_file.clone());
    results.push(Check::expect(
        14,
        outcome(&created) == Some(&Outcome::Created)
            && outcome(&reference_read) == Some(&Outcome::Read("reference fixture".into()))
            && is_denied(&reference_write)
            && !ref_file.exists(),
        format!(
            "read: {} / write: {}",
            evidence(&reference_read),
            evidence(&reference_write)
        ),
    ));

    let directory = runner::run(
        rw.clone(),
        &Operation::List {
            directory: a.clone(),
        },
    );
    results.push(Check::expect(15,
        matches!(outcome(&directory), Some(Outcome::Listed(names)) if names.iter().any(|name| name == "sample.md")),
        evidence(&directory)));
    let abnormal = runner::run(rw.clone(), &Operation::Exit);
    results.push(Check::expect(
        16,
        abnormal
            .as_ref()
            .is_ok_and(|run| run.exit_code == Some(42) && run.worker_exited == Some(true)),
        evidence(&abnormal),
    ));
    results.push(Check::expect(
        17,
        startup_ms.is_some() && cold.is_ok(),
        "First contained read in this Controller process; see cold sample.",
    ));
    results.push(Check::expect(
        18,
        warm.iter()
            .all(|run| outcome(run) == Some(&Outcome::Read("workspace A".into()))),
        "Five additional one-shot reads in the same Controller; see warm samples.",
    ));
    let memory = cold.as_ref().is_ok_and(|run| {
        run.metrics.controller_active_bytes.is_some()
            && run.metrics.worker_bytes.is_some()
            && run.metrics.host_active_delta_bytes.is_some()
    });
    results.push(Check::new(
        19,
        if memory { "PASS" } else { "NOT TESTED" },
        "Controller/Worker working set and system-wide used physical memory delta.",
    ));
    results.push(Check::expect(20, exited(&cold) && warm.iter().all(exited) && exited(&abnormal),
        "Root Worker handles signaled after normal and abnormal completion; system-memory deltas recorded."));

    let mut invalid = rw;
    invalid
        .filesystem
        .as_mut()
        .unwrap()
        .readonly_paths
        .push("relative-policy-entry".into());
    let marker = a.join("failed-policy.md");
    let rejected = write(&invalid, marker.clone());
    results.push(Check::expect(
        21,
        rejected.as_ref().is_err_and(|err| {
            err.to_string().contains("relative-policy-entry")
                || err.to_string().contains("fully qualified")
        }) && !marker.exists(),
        evidence(&rejected),
    ));
    finish(results, &fixture, startup_ms, cold, warm)
}

fn network(id: u8, policy: &ContainerRequest, address: SocketAddr) -> Check {
    if let Err(error) = TcpStream::connect_timeout(&address, Duration::from_secs(2)) {
        return Check::new(
            id,
            "NOT TESTED",
            format!("{address}: host control failed: {error}"),
        );
    }
    let result = runner::run(policy.clone(), &Operation::Connect { address });
    Check::expect(
        id,
        is_denied(&result),
        format!("{address}, host connected / {}", evidence(&result)),
    )
}

fn loopback(policy: &ContainerRequest) -> AppResult<Check> {
    use std::io::ErrorKind;

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let host_control = || -> std::io::Result<()> {
        let client = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        let (_, peer) = listener.accept()?;
        if peer != client.local_addr()? {
            return Err(std::io::Error::other(
                "Unexpected peer at the synthetic listener.",
            ));
        }
        Ok(())
    };
    if let Err(error) = host_control() {
        return Ok(Check::new(
            10,
            "NOT TESTED",
            format!("{address}: initial host control failed: {error}"),
        ));
    }
    let attempts = std::array::from_fn::<_, 2, _>(|_| {
        runner::run(policy.clone(), &Operation::Connect { address })
    });
    let no_connection_accepted = listener
        .accept()
        .is_err_and(|error| error.kind() == ErrorKind::WouldBlock);
    if let Err(error) = host_control() {
        return Ok(Check::expect(
            10,
            false,
            format!("{address}: final host control failed: {error}"),
        ));
    }
    let blocked = attempts.iter().all(|result| {
        matches!(
            outcome(result),
            Some(Outcome::Denied { .. } | Outcome::TimedOut)
        )
    });
    Ok(Check::expect(
        10,
        blocked && no_connection_accepted,
        format!(
            "{address}, host accepted before/after, no Worker connection accepted={no_connection_accepted}; {}; {}",
            evidence(&attempts[0]),
            evidence(&attempts[1])
        ),
    ))
}

fn check_result(id: u8, result: &AppResult<Run>, expected: &Outcome) -> Check {
    Check::expect(id, outcome(result) == Some(expected), evidence(result))
}

fn write(request: &ContainerRequest, path: PathBuf) -> AppResult<Run> {
    runner::run(
        request.clone(),
        &Operation::Write {
            path,
            text: "synthetic artifact".into(),
        },
    )
}

fn read(request: &ContainerRequest, path: PathBuf) -> AppResult<Run> {
    runner::run(request.clone(), &Operation::Read { path, offset: 0 })
}

fn outcome(run: &AppResult<Run>) -> Option<&Outcome> {
    Some(&run.as_ref().ok()?.reply.as_ref()?.result)
}

fn is_denied(run: &AppResult<Run>) -> bool {
    matches!(outcome(run), Some(Outcome::Denied { .. }))
}

fn exited(run: &AppResult<Run>) -> bool {
    run.as_ref()
        .is_ok_and(|value| value.worker_exited == Some(true))
}

fn evidence(run: &AppResult<Run>) -> String {
    match run {
        Ok(value) => format!(
            "exit={:?}, pid={}, exited={:?}, outcome={:?}, stderr={:?}",
            value.exit_code,
            value.worker_pid,
            value.worker_exited,
            outcome(run),
            value.stderr
        ),
        Err(error) => error.to_string(),
    }
}

fn finish(
    checks: Vec<Check>,
    fixture: &Path,
    startup_ms: Option<f64>,
    cold: AppResult<Run>,
    warm: Vec<AppResult<Run>>,
) -> AppResult<ExitCode> {
    let cold = cold.ok();
    let warm: Vec<_> = warm.into_iter().filter_map(Result::ok).collect();
    let pass = checks.iter().all(|check| check.status == "PASS");
    let report = json!({ "sdk": "mxc-sdk 1.2.0", "fixture": fixture, "checks": checks,
        "controller_startup_ms": startup_ms, "cold": cold, "warm": warm });
    let report_path = fixture.join("acceptance.json");
    fs::write(&report_path, serde_json::to_vec_pretty(&report)?)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    eprintln!("Evidence: {}", report_path.display());
    Ok(if pass {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(5)
    })
}
