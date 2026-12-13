use std::path::Path;

use crate::model::{ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeSpec};

pub fn parse(_bytes: &[u8]) -> Result<Quota, ProbeError> {
    todo!()
}

pub fn spec(_home: &Path, _env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    todo!()
}
