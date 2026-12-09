fn main() {
    // The teleprompter panel hosts a WKWebView.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=WebKit");
        // Voice follow: microphone capture + on-device speech recognition.
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=Speech");
        // Secret censor: on-device OCR (Vision) and screen capture. ScreenCaptureKit
        // (macOS 12.3+) is weak-linked so older systems still launch the app; the
        // code checks for its classes at runtime.
        println!("cargo:rustc-link-lib=framework=Vision");
        println!("cargo:rustc-link-arg=-weak_framework");
        println!("cargo:rustc-link-arg=ScreenCaptureKit");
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
