use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use crate::model::ProbeError;

pub struct ProbeEnv {
    pub home: PathBuf,
    pub work_dir: PathBuf,
}

pub enum ProbeInput {
    Null,
    Bytes(Vec<u8>),
    Interactive {
        bytes: Vec<u8>,
        done: fn(&[u8]) -> bool,
    },
}

pub struct ProbeSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub work_dir: PathBuf,
    pub input: ProbeInput,
    pub timeout: Duration,
}

pub const TIMEOUT: Duration = Duration::from_secs(20);
pub const OUTPUT_CAP: usize = 256 * 1024;

pub fn run(_spec: &ProbeSpec) -> Result<Vec<u8>, ProbeError> {
    todo!()
}
