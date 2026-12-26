fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=ui/icons/onda.ico");
        winresource::WindowsResource::new()
            .set_icon_with_id("ui/icons/onda.ico", "1")
            .set("ProductName", "Onda")
            .set("FileDescription", "Onda")
            .set("OriginalFilename", "Onda.exe")
            .compile()
            .expect("Failed to embed Onda icon in the Windows executable");
    }
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino-light".into());
    slint_build::compile_with_config("ui/main.slint", config).unwrap();
}
