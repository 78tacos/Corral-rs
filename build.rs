// Embeds the icon, version info and application manifest (per-monitor DPI, common controls v6)
// into every binary this package builds, including examples and tests.
fn main() {
    println!("cargo:rerun-if-changed=resources/corral.rc");
    println!("cargo:rerun-if-changed=resources/app.manifest");
    println!("cargo:rerun-if-changed=resources/corral.ico");
    embed_resource::compile_for_everything("resources/corral.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
