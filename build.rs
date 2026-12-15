fn main() {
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
