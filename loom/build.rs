fn main() {
    // rust-embed needs the folder to exist, and new hashed bundle files must trigger a rebuild.
    std::fs::create_dir_all("../web/dist").expect("create ../web/dist");
    println!("cargo:rerun-if-changed=../web/dist");
}
