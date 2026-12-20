//! Launch the same standalone protocol peer on Unix and Windows.
#[path = "node_executable.rs"]
mod node_executable;
use oar::Installation;
use std::path::Path;

pub fn install(dir: &Path, source: &str, version: &str) -> Installation {
    Installation::executable(
        node_executable::executable(dir, source),
        Some(version.into()),
    )
}
