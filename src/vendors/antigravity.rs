use std::path::Path;

use crate::model::{ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeSpec};

pub fn parse(_bytes: &[u8]) -> Result<Quota, ProbeError> {
    todo!()
}

pub fn spec(_program: &Path, _env: &ProbeEnv) -> ProbeSpec {
    todo!()
}
