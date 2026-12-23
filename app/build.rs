fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../packaging/nexus.ico")
            .set("ProductName", "NEXUS")
            .set("FileDescription", "NEXUS: conversa e tela compartilhada")
            .set("CompanyName", "EliaxZen")
            .set("LegalCopyright", "Copyright (c) EliaxZen. GPL-3.0-or-later")
            .set("Comments", "https://github.com/EliaxZen/nexus")
            .set("InternalName", "nexus")
            .set("OriginalFilename", "nexus.exe")
            .set_manifest_file("../packaging/nexus.manifest");
        println!("cargo:rerun-if-changed=../packaging/nexus.manifest");
        r.compile().unwrap();
    }
}
