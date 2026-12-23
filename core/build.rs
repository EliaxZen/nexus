use std::{env, path::PathBuf};

fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let emulator = os == "android" && env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "x86_64";
    let ff = root.join("third_party/ffmpeg").join(if emulator { "android-x86_64" } else { &os });
    println!("cargo:rerun-if-changed=native/nxvideo.c");
    println!("cargo:rerun-if-changed={}", ff.join("lib/libavcodec.a").display());
    if !ff.join("lib/libavcodec.a").exists() {
        panic!("FFmpeg ausente. Rode antes: tools/build-ffmpeg.sh {os}");
    }
    cc::Build::new().file("native/nxvideo.c").include(ff.join("include")).warnings(true).compile("nxvideo");
    println!("cargo:rustc-link-search=native={}", ff.join("lib").display());
    for l in ["avfilter", "avcodec", "swscale", "avutil"] {
        println!("cargo:rustc-link-lib=static={l}");
    }
    match os.as_str() {
        "windows" => {
            println!("cargo:rustc-link-lib=static=x264");
            // libstdc++ e winpthread estáticos: o .exe não depende de DLLs do mingw.
            let gcc = |f: &str| {
                let o = std::process::Command::new("x86_64-w64-mingw32-g++").arg(format!("-print-file-name={f}")).output().expect("mingw-w64");
                PathBuf::from(String::from_utf8(o.stdout).unwrap().trim()).parent().unwrap().to_owned()
            };
            println!("cargo:rustc-link-search=native={}", gcc("libstdc++.a").display());
            println!("cargo:rustc-link-lib=static=stdc++");
            for l in ["ole32", "oleaut32", "user32", "gdi32", "d3d11", "dxgi", "dxguid", "bcrypt", "mfuuid", "strmiids", "uuid", "shlwapi", "psapi", "runtimeobject"] {
                println!("cargo:rustc-link-lib={l}");
            }
        }
        "android" => {
            for l in ["mediandk", "android", "log"] {
                println!("cargo:rustc-link-lib={l}");
            }
        }
        _ => {
            println!("cargo:rustc-link-lib=static=x264");
            println!("cargo:rustc-link-lib=m");
        }
    }
}
