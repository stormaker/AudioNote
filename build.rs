fn main() {
    println!("cargo:rerun-if-changed=bundle/Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let info = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle/Info.plist");
    println!(
        "cargo:rustc-link-arg-bin=audionote=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        info.display()
    );
}
