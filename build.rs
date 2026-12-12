use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=windows/browser.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Stage the icon so the Windows SDK can read it when the source lives in WSL.
        let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
        let icon = out.join("browser.ico");
        fs::copy("windows/browser.ico", &icon).expect("stage the Windows app icon");
        let resources = out.join("browser.rc");
        fs::write(&resources, format!("#pragma code_page(65001)\n1 ICON {icon:?}\n"))
            .expect("write the Windows icon resource");
        winresource::WindowsResource::new()
            .set_resource_file(resources.to_str().expect("resource path is UTF-8"))
            .compile()
            .expect("compile the Windows app icon");
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The Windows SDK manifest tool needs a local path when the source lives in WSL.
        let manifest = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"))
            .join("app.manifest");
        std::fs::copy("app.manifest", &manifest).expect("stage the Windows app manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    }
    // Keep the microphone and speech usage strings available in portable macOS builds too.
    println!("cargo:rerun-if-changed=macos/Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("macos").join("Info.plist");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
    }
}
