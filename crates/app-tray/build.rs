use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let manifest_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest_path.display());

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        if let Ok(abs) = manifest_path.canonicalize() {
            // Strip \\?\ prefix for link.exe /MANIFESTINPUT compatibility
            let clean = abs
                .to_string_lossy()
                .strip_prefix(r"\\?\")
                .unwrap_or(&abs.to_string_lossy())
                .to_owned();
            println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{clean}");
        }
    }
}
