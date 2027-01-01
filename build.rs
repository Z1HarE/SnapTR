fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.res");
    println!(
        "cargo:rustc-link-arg-bins={}/app.res",
        std::env::var("CARGO_MANIFEST_DIR").unwrap()
    );
}
