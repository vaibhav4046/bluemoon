//! Extra system libraries the statically linked sherpa-onnx / ONNX Runtime
//! needs on Windows. The sys crate links its own libraries but not every
//! Windows import the static archives reference (ETW telemetry, registry in
//! espeak-ng), so the final link would fail without these.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        for lib in ["advapi32", "ole32", "oleaut32", "userenv", "ws2_32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
