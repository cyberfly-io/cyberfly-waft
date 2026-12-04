fn main() {
    #[cfg(feature = "litert-lm")]
    {
        use std::{env, path::PathBuf};
        let sdk = PathBuf::from(
            env::var_os("LITERT_LM_SDK")
                .expect("Set LITERT_LM_SDK to the extracted C API 1.1.0 SDK"),
        );
        let platform = match env::var("TARGET").unwrap().as_str() {
            "aarch64-linux-android" => "android_arm64",
            "x86_64-linux-android" => "android_x86_64",
            "x86_64-pc-windows-msvc" => "windows_x86_64/lib",
            "x86_64-unknown-linux-gnu" => "linux_x86_64",
            other => panic!("Unsupported LiteRT-LM SDK target {other}"),
        };
        println!("cargo:rerun-if-env-changed=LITERT_LM_SDK");
        println!("cargo:rerun-if-changed=src/inference/litert_bridge.cpp");
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .include(sdk.join("include"))
            .file("src/inference/litert_bridge.cpp")
            .compile("waft_litert");
        println!(
            "cargo:rustc-link-search=native={}",
            sdk.join("lib").join(platform).display()
        );
        println!("cargo:rustc-link-lib=dylib=litert-lm");
    }
}
