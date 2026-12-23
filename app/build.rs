fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../packaging/nexus.ico").set("ProductName", "NEXUS").set("FileDescription", "NEXUS");
        r.compile().unwrap();
    }
}
