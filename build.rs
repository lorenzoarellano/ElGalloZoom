fn main() {
    // The teleprompter panel hosts a WKWebView.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=WebKit");
        // Voice follow: microphone capture + on-device speech recognition.
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=Speech");
    }
    #[cfg(target_os = "windows")]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
            let mut res = winres::WindowsResource::new();
            if std::path::Path::new("assets/icon.ico").exists() {
                res.set_icon("assets/icon.ico");
            }
            res.set("ProductName", "ELGalloZoom (EGZ)");
            res.set("FileDescription", "ELGalloZoom - Smooth Screen Magnifier");
            let _ = res.compile();
        }
    }
}
