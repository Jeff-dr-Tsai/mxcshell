use std::{io::Write, time::Instant};

use mxc_artifact_workspace::{Operation, REQUEST_LIMIT, Reply};
use mxc_sdk::v1::{self, ContainerRequest, WaitResult};
use serde::Serialize;

use crate::{AppResult, host};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

pub fn verify_worker_health(request: ContainerRequest) -> AppResult<()> {
    let mut challenge = [0u8; 32];
    // SAFETY: the buffer is valid for exactly 32 bytes; the system-preferred
    // RNG requires no algorithm handle.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            challenge.as_mut_ptr(),
            challenge.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err("Could not generate the Worker health challenge.".into());
    }
    let result = run(request, &Operation::Health { challenge })?;
    if !health_ok(&result, &challenge) {
        return Err("Isolated Worker health verification failed.".into());
    }
    Ok(())
}

fn health_ok(result: &Run, challenge: &[u8; 32]) -> bool {
    result.exit_code == Some(0)
        && !result.timed_out
        && result.warnings.is_empty()
        && result.reply.as_ref().is_some_and(|reply| {
            matches!(&reply.result,
            mxc_artifact_workspace::Outcome::Healthy { challenge: actual } if actual == challenge)
        })
}

#[derive(Serialize)]
pub struct Run {
    pub reply: Option<Reply>,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stderr: String,
    pub warnings: Vec<String>,
    pub worker_pid: u32,
    pub worker_exited: Option<bool>,
    pub metrics: Metrics,
}

#[derive(Serialize)]
pub struct Metrics {
    pub spawn_ms: f64,
    pub wait_and_cleanup_ms: f64,
    pub one_shot_ms: f64,
    pub controller_before_bytes: Option<usize>,
    pub controller_active_bytes: Option<usize>,
    pub controller_after_bytes: Option<usize>,
    pub worker_bytes: Option<usize>,
    pub host_active_delta_bytes: Option<i64>,
    pub host_after_delta_bytes: Option<i64>,
}

pub fn run(request: ContainerRequest, operation: &Operation) -> AppResult<Run> {
    let start = Instant::now();
    let controller_before_bytes = host::controller_memory();
    let host_before = host::used_memory();
    let mut message = serde_json::to_vec(operation)?;
    message.push(b'\n');
    if message.len() as u64 > REQUEST_LIMIT {
        return Err("Request exceeds the IPC size limit.".into());
    }
    let spawn = Instant::now();
    let mut process =
        v1::spawn(request, Default::default()).map_err(|error| format!("{error:?}"))?;
    let spawn_ms = millis(spawn);
    let worker_pid = process.id();
    let worker = host::WorkerHandle::open(worker_pid);
    let worker_bytes = worker.as_ref().and_then(host::WorkerHandle::working_set);
    let controller_active_bytes = host::controller_memory();
    let host_active_delta_bytes = delta(host::used_memory(), host_before);
    let sent = process
        .take_stdin()
        .ok_or("Expected an MXC stdin pipe.")?
        .write_all(&message);
    let waiting = Instant::now();
    let result = process
        .wait_with_output_detailed()
        .map_err(|error| format!("{error:?}"))?;
    let wait_and_cleanup_ms = millis(waiting);
    let one_shot_ms = millis(start);
    let worker_exited = worker.as_ref().map(host::WorkerHandle::exited);
    drop(worker);
    let (reply, exit_code, timed_out) = match result.outcome {
        WaitResult::Exited(0) => {
            sent?;
            (
                Some(serde_json::from_slice(&result.stdout)?),
                Some(0),
                false,
            )
        }
        WaitResult::Exited(code) => (None, Some(code), false),
        WaitResult::TimedOut => (None, None, true),
    };
    Ok(Run {
        reply,
        exit_code,
        timed_out,
        worker_pid,
        worker_exited,
        warnings: result.warnings,
        stderr: String::from_utf8_lossy(&result.stderr).into_owned(),
        metrics: Metrics {
            spawn_ms,
            wait_and_cleanup_ms,
            one_shot_ms,
            controller_before_bytes,
            controller_active_bytes,
            controller_after_bytes: host::controller_memory(),
            worker_bytes,
            host_active_delta_bytes,
            host_after_delta_bytes: delta(host::used_memory(), host_before),
        },
    })
}

fn delta(active: Option<i64>, baseline: Option<i64>) -> Option<i64> {
    Some(active? - baseline?)
}

fn millis(timer: Instant) -> f64 {
    timer.elapsed().as_secs_f64() * 1_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use mxc_artifact_workspace::Outcome;

    fn sample(outcome: Option<Outcome>) -> Run {
        Run {
            reply: outcome.map(|result| Reply {
                result,
                operation_ms: 0.0,
            }),
            exit_code: Some(0),
            timed_out: false,
            stderr: String::new(),
            warnings: vec![],
            worker_pid: 1,
            worker_exited: Some(true),
            metrics: Metrics {
                spawn_ms: 0.0,
                wait_and_cleanup_ms: 0.0,
                one_shot_ms: 0.0,
                controller_before_bytes: None,
                controller_active_bytes: None,
                controller_after_bytes: None,
                worker_bytes: None,
                host_active_delta_bytes: None,
                host_after_delta_bytes: None,
            },
        }
    }

    #[test]
    fn health_requires_the_correct_reply_and_a_clean_worker_exit() {
        let challenge = [7u8; 32];
        let mut result = sample(Some(Outcome::Healthy { challenge }));
        assert!(health_ok(&result, &challenge));
        assert!(!health_ok(&result, &[8u8; 32]));
        result.exit_code = Some(1);
        assert!(!health_ok(&result, &challenge));
        result.exit_code = Some(0);
        result.timed_out = true;
        assert!(!health_ok(&result, &challenge));
        result.timed_out = false;
        result.warnings.push("warning".into());
        assert!(!health_ok(&result, &challenge));
        assert!(!health_ok(&sample(None), &challenge));
        assert!(!health_ok(&sample(Some(Outcome::Created)), &challenge));
    }
}
