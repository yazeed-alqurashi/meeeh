fn main() {
    println!("cargo:rerun-if-changed=res/meeeh.rc");
    println!("cargo:rerun-if-changed=res/meeeh.manifest");
    println!("cargo:rerun-if-changed=res/meeeh.ico");
    println!("cargo:rerun-if-changed=res/meeeh-personal.ico");
    // Personal builds use the provided character icon; public builds keep the plain moon icon.
    let personal = std::env::var_os("CARGO_FEATURE_PERSONAL_BACKGROUND").is_some();
    let macros: &[&str] = if personal { &["MEEEH_PERSONAL"] } else { &[] };
    embed_resource::compile("res/meeeh.rc", macros).manifest_required().unwrap();
}
