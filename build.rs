fn main() {
    use std::{env, fs, io::ErrorKind, path::PathBuf};

    const LOCAL_LX_SCRIPT: &str = "assets/lx-fish-music.js";
    println!("cargo:rerun-if-changed={LOCAL_LX_SCRIPT}");
    let lx_script = match fs::read(LOCAL_LX_SCRIPT) {
        Ok(script) => script,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("unable to read the local LX script: {error}"),
    };
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(out_dir.join("builtin-lx.js"), lx_script).expect("write embedded LX script");

    println!("cargo:rerun-if-changed=assets/qingyin.manifest");
    println!("cargo:rerun-if-changed=assets/kumori.ico");
    println!("cargo:rerun-if-changed=assets/qingyin.rc");
    println!("cargo:rerun-if-changed=assets/YesPlayMusic-LICENSE.txt");
    println!("cargo:rerun-if-changed=assets/fonts/OFL.txt");
    println!("cargo:rerun-if-changed=assets/WanaKana-LICENSE.txt");
    println!("cargo:rerun-if-changed=assets/THIRD-PARTY-NOTICES.txt");
    let version = [
        concat!("KM_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
        concat!("KM_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
        concat!("KM_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
        concat!("KM_VERSION=", env!("CARGO_PKG_VERSION")),
    ];
    embed_resource::compile("assets/qingyin.rc", version)
        .manifest_required()
        .expect("Windows application resources");
}
