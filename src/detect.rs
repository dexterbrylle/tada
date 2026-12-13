use std::path::{Path, PathBuf};

use crate::model::Vendor;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub vendor: Vendor,
    pub program: Option<PathBuf>,
}

pub fn detect(
    _home: &Path,
    _search: &[PathBuf],
    _shell: &dyn Fn(&str) -> Option<PathBuf>,
) -> Vec<Installed> {
    todo!()
}

pub fn search_dirs(_home: &Path) -> Vec<PathBuf> {
    todo!()
}

pub fn shell_lookup(_name: &str) -> Option<PathBuf> {
    todo!()
}
