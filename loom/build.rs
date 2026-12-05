fn main() {
    // rust-embed needs the folder to exist, and new hashed bundle files must trigger a rebuild.
    std::fs::create_dir_all("../web/dist").expect("create ../web/dist");
    println!("cargo:rerun-if-changed=../web/dist");
    // CER-652: Windows gives a program's main thread 1 MB of stack, where macOS and Linux give 8 MB; loom's commands
    // were written against 8 MB, so its binaries ask Windows for the same.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => println!("cargo:rustc-link-arg-bins=/STACK:8388608"),
            _ => println!("cargo:rustc-link-arg-bins=-Wl,--stack,8388608"),
        }
    }
}
