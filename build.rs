#![forbid(unsafe_code)]
// Use the same vendored files in a Git checkout and in a packaged crate.
#[cfg(feature = "sdk")]
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
#[cfg(feature = "sdk")]
use serde_json::{Value, json};
#[cfg(feature = "sdk")]
use std::{env, fs, io, path::Path};

#[cfg(feature = "sdk")]
fn icon(dir: &Path, id: &str) -> io::Result<Option<String>> {
    // Match encodeURIComponent in packages/oar/src/brands.ts.
    const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    match fs::read_to_string(dir.join(format!("{id}.svg"))) {
        Ok(svg) => Ok(Some(format!(
            "data:image/svg+xml,{}",
            utf8_percent_encode(&svg, URI_COMPONENT)
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(feature = "sdk")]
fn main() -> io::Result<()> {
    let assets = Path::new("assets/upstream");
    let out = env::var_os("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let dir = assets.join("brands");
    let versions = assets.join("suggested-versions.json");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rerun-if-changed={}", versions.display());
    println!("cargo:rerun-if-changed=assets/runtime-brands.json");
    fs::copy(versions, out.join("suggested-versions.json"))?;
    let mut brands: serde_json::Map<String, Value> =
        serde_json::from_slice(&fs::read("assets/runtime-brands.json")?)?;
    for (id, name) in &mut brands {
        let mut brand = json!({"name": name, "icon":icon(&dir, id)?});
        for theme in ["light", "dark"] {
            if let Some(uri) = icon(&dir, &format!("{id}-on-{theme}"))? {
                brand["icons"][theme] = uri.into();
            }
        }
        *name = brand;
    }
    fs::write(
        out.join("runtime-brands.json"),
        serde_json::to_vec(&brands)?,
    )
}

#[cfg(not(feature = "sdk"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
