fn main() {
    // Element debug info lets the tests find widgets by their accessible label.
    // Only debug builds (which is what `cargo test` uses) carry it.
    let debug_build = std::env::var("PROFILE").as_deref() == Ok("debug");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_debug_info(debug_build);
    slint_build::compile_with_config("ui/main.slint", config).expect("failed to compile Slint UI");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=ngplus.manifest");
        println!("cargo:rerun-if-changed=../../assets/ngplus.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_manifest_file("ngplus.manifest")
            .set_icon("../../assets/ngplus.ico")
            .set("ProductName", "NewGame+")
            .set("FileDescription", "NewGame+")
            .set("OriginalFilename", "ngplus.exe")
            .set("LegalCopyright", "MIT License, NewGame+ contributors");
        res.compile().expect("failed to embed Windows resources");
    }
}
