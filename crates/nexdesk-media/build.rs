use std::{env, path::Path};

fn main() {
    #[cfg(feature = "webrtc")]
    build_video_pixels();
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") if cfg!(feature = "webrtc") => {
            // The packaged WebRTC portal backend uses GIO even in an X11 build.
            pkg_config::probe_library("gio-2.0")
                .expect("GIO development files are required for Linux desktop capture");
        }
        Ok("windows") => build_windows_media(),
        Ok("macos") if cfg!(feature = "webrtc") => {
            let source = "../../native/macos/event_capture.m";
            println!("cargo:rerun-if-changed={source}");
            println!("cargo:rerun-if-changed=../../native/video/event_capture.h");
            cc::Build::new()
                .file(source)
                .flag("-fobjc-arc")
                .compile("nexdesk_event_capture");
            for framework in ["CoreGraphics", "CoreMedia", "Foundation"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
            println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
        }
        _ => {}
    }
}

#[cfg(feature = "webrtc")]
fn build_video_pixels() {
    let source = Path::new("../../native/video");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    if webrtc_sys_build::custom_dir().is_none() {
        webrtc_sys_build::download_webrtc().expect("WebRTC SDK for pixel conversion");
    }
    let mut build = cc::Build::new();
    let sdk = webrtc_sys_build::webrtc_dir();
    build
        .include(sdk.join("include/third_party/libyuv/include"))
        .include(source)
        .file(source.join("sdr_pixels.c"));
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let apple = Path::new("../../native/macos/video_pixels.c");
        println!("cargo:rerun-if-changed={}", apple.display());
        build.file(apple);
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
    build.compile("nexdesk_video_pixels");
}

fn build_windows_media() {
    let source = Path::new("../../native/windows");
    for file in [
        "mf_transform.h",
        "mf_h264.h",
        "encoder_rate.h",
        "mf_decode.h",
        "video_color.h",
        "desktop_duplication.h",
        "capture_surface.h",
        "nvidia_444.h",
        "nvidia_driver.h",
    ] {
        println!("cargo:rerun-if-changed={}", source.join(file).display());
    }
    println!("cargo:rerun-if-changed=../../native/video/event_capture.h");
    let mut build = cc::Build::new();
    for file in [
        "capture_surface.cpp",
        "desktop_duplication.cpp",
        "event_capture.cpp",
        "mf_h264.cpp",
        "mf_decode.cpp",
        "nvenc_444.cpp",
        "nvdec_444.cpp",
    ] {
        let path = source.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        build.file(path);
    }
    build
        .cpp(true)
        .std("c++17")
        .define("NOMINMAX", None)
        .flag_if_supported("/EHsc")
        .compile("nexdesk_windows_media");
    println!(
        "cargo:rerun-if-changed={}",
        source.join("vendor/ffnvcodec").display()
    );
    for library in [
        "mfplat",
        "mfuuid",
        "ole32",
        "strmiids",
        "windowsapp",
        "d3d11",
        "d3dcompiler",
        "dxgi",
        "dxguid",
        "dwmapi",
        "winmm",
    ] {
        println!("cargo:rustc-link-lib={library}");
    }
}
