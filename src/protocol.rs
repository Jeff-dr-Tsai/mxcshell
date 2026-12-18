use std::{io, net::SocketAddr, path::PathBuf};

use serde::{Deserialize, Serialize};

pub const TEXT_LIMIT: usize = 24_000;
pub const REQUEST_LIMIT: u64 = 160_000;

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    List {
        directory: PathBuf,
    },
    Read {
        path: PathBuf,
        #[serde(default)]
        offset: u64,
    },
    Write {
        path: PathBuf,
        text: String,
    },
    Connect {
        address: SocketAddr,
    },
    Exit,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub result: Outcome,
    pub operation_ms: f64,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Listed(Vec<String>),
    Read(String),
    ReadPage {
        text: String,
        offset: u64,
        next_offset: Option<u64>,
    },
    Created,
    Connected,
    Denied {
        code: Option<i32>,
    },
    TimedOut,
    Error {
        code: Option<i32>,
        message: String,
    },
}

impl Outcome {
    pub fn from_io(error: io::Error) -> Self {
        let code = error.raw_os_error();
        if error.kind() == io::ErrorKind::PermissionDenied || code == Some(10013) {
            Self::Denied { code }
        } else if error.kind() == io::ErrorKind::TimedOut {
            Self::TimedOut
        } else {
            Self::Error {
                code,
                message: error.to_string(),
            }
        }
    }
}
