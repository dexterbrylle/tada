use std::path::Path;

use crate::model::{ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeSpec};

// The API-key output shape for Quota::NoPlanLimits is unverified.

pub fn parse(_bytes: &[u8], _now: i64) -> Result<Quota, ProbeError> {
    todo!()
}

pub fn spec(_program: &Path, _env: &ProbeEnv) -> ProbeSpec {
    todo!()
}
