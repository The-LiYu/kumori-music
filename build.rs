fn main() {
    println!("cargo:rerun-if-changed=assets/qingyin.manifest");
    println!("cargo:rerun-if-changed=assets/yesplaymusic.ico");
    println!("cargo:rerun-if-changed=assets/qingyin.rc");
    println!("cargo:rerun-if-changed=assets/YesPlayMusic-LICENSE.txt");
    println!("cargo:rerun-if-changed=assets/fonts/OFL.txt");
    embed_resource::compile("assets/qingyin.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Windows application resources");
}
