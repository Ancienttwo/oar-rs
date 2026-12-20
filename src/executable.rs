//! Resolve explicit commands and absolute PATH entries for probes and Windows shims.
use crate::Environment;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(crate) fn env_value(env: &Environment, key: &str) -> Option<OsString> {
    #[cfg(windows)]
    let value = env
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value);
    #[cfg(not(windows))]
    let value = env.get(key);
    match value {
        Some(v) => v.as_ref().map(OsString::from),
        None => std::env::var_os(key),
    }
}
pub(crate) fn search_path(env: &Environment) -> Option<OsString> {
    let paths = env_value(env, "PATH")?;
    // An empty PATH entry also names the current directory on POSIX.
    let mut dirs = std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .peekable();
    dirs.peek()?;
    std::env::join_paths(dirs).ok()
}
pub(crate) fn bare(program: &Path) -> bool {
    program.file_name() == Some(program.as_os_str())
}
pub(crate) fn resolve_bin(program: &Path, env: &Environment) -> Option<PathBuf> {
    let paths = if program.is_absolute() {
        OsString::new()
    } else if bare(program) {
        search_path(env)?
    } else {
        return None;
    };
    which::which_in(program, Some(paths), Path::new(""))
        .ok()
        .filter(|p| p.is_absolute())
}
