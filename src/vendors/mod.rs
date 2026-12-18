pub mod antigravity;
pub(crate) mod balance;
pub mod claude;
pub mod codex;
pub mod deepseek;
pub mod moonshot;

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn starts_object(bytes: &[u8]) -> bool {
    bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
}

/// Read a bounded snapshot. Nonblocking open keeps a FIFO from stalling
/// the worker before we can inspect the opened file.
fn read_state_file(path: &Path) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Reject a file that grew or shrank while we read it.
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    file.take(metadata.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}
