use std::path::Path;

use crate::model::{ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeSpec};

pub const URL: &str = "https://api.moonshot.ai/v1/users/me/balance";

pub fn parse(_bytes: &[u8]) -> Result<Quota, ProbeError> {
    Err(ProbeError::Failed("not implemented".into()))
}

pub fn spec(_home: &Path, _env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    Err(ProbeError::Failed("not implemented".into()))
}
