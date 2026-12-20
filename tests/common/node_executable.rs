//! Launch the same standalone protocol peer on Unix and Windows.
use std::{fs, path::Path};

pub fn executable(dir: &Path, source: &str) -> std::path::PathBuf {
    fs::write(dir.join("peer.mjs"), source).unwrap();
    #[cfg(windows)]
    let path = {
        let path = dir.join("peer.cmd");
        fs::write(&path, r#"@node "%~dp0\peer.mjs" %*"#).unwrap();
        path
    };
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("peer");
        fs::write(
            &path,
            "#!/bin/sh\nexec node \"$(dirname \"$0\")/peer.mjs\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    path
}
