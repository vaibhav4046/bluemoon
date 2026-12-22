//! Puts the Blue Moon icon into `bluemoon.exe` (Explorer, Start menu, tray).
//! The resource file is made by `python scripts/brand.py`; MSVC link.exe reads it directly.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/bluemoon.res");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
        println!("cargo:rustc-link-arg-bins={dir}/../../assets/bluemoon.res");
    }
}
