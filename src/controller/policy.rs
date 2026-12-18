use std::path::{Path, PathBuf};

use mxc_sdk::v1::{
    ClipboardPolicy, ContainerRequest, Containment, FilesystemPolicy, NetworkAction,
    NetworkEgressPolicy, NetworkIngressPolicy, NetworkPolicy, UiPolicy,
};

use crate::AppResult;

pub fn build(
    worker: &Path,
    workspace: &Path,
    writable: bool,
    references: &[PathBuf],
) -> AppResult<ContainerRequest> {
    let worker = worker.to_str().ok_or("Worker path is not Unicode.")?;
    let workspace = workspace.to_str().ok_or("Workspace path is not Unicode.")?;
    let mut filesystem = FilesystemPolicy {
        readonly_paths: vec![worker.to_owned()],
        ..Default::default()
    };
    for reference in references {
        filesystem.readonly_paths.push(
            reference
                .to_str()
                .ok_or("Reference path is not Unicode.")?
                .to_owned(),
        );
    }
    if writable {
        filesystem.readwrite_paths.push(workspace.to_owned());
    } else {
        filesystem.readonly_paths.push(workspace.to_owned());
    }
    let deny = Some(NetworkAction::Deny);
    Ok(ContainerRequest {
        containment: Containment::ProcessContainer(Default::default()),
        filesystem: Some(filesystem),
        working_directory: Some(workspace.to_owned()),
        network: Some(NetworkPolicy {
            egress: Some(NetworkEgressPolicy {
                default: deny,
                ..Default::default()
            }),
            ingress: Some(NetworkIngressPolicy {
                default: deny,
                host_loopback: deny,
            }),
            runtime_config: None,
        }),
        ui: Some(UiPolicy {
            disable: true,
            clipboard: ClipboardPolicy::None,
            allow_input_injection: false,
        }),
        environment: Some(vec![
            ("SYSTEMROOT".into(), std::env::var("SYSTEMROOT")?),
            ("LOCALAPPDATA".into(), std::env::var("LOCALAPPDATA")?),
        ]),
        inherit_default_environment: Some(false),
        timeout_ms: Some(10_000),
        ..ContainerRequest::new(format!("\"{worker}\""))
    })
}
