fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/STACK:8388608");
        }
        let rc = "../desegnos-desktop/windows/app-icon.rc";
        println!("cargo:rerun-if-changed={rc}");
        println!("cargo:rerun-if-changed=../desegnos-desktop/icons/icon.ico");
        embed_resource::compile_for(rc, ["desegnos-gpui"], embed_resource::NONE)
            .manifest_required()
            .expect("embed Desegnos Windows icon");
    }
}
