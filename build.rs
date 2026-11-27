fn main() {
    // The frontend bundle is embedded with include_dir!, which cargo doesn't track on stable.
    println!("cargo:rerun-if-changed=assets/dist");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/icon.ico", "1");
        res.set("FileDescription", "fast-md");
        res.set("ProductName", "fast-md");
        res.compile().expect("failed to compile Windows resources");
    }
}
