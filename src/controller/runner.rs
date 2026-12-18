use std::{io::Write, time::Instant};

use mxc_artifact_workspace::{Operation, REQUEST_LIMIT, Reply};
use mxc_sdk::v1::{self, ContainerRequest, WaitResult};
use serde::Serialize;

use crate::{AppResult, host};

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
