//! Legt die CEF-Laufzeit neben den HTML-Renderer – der Code liegt in der gemeinsamen Crate kuh-output
//! (crates/kuh-output/src/cef_bundle.rs). Aufruf: `kuhplay-cef-bundle [ZIELORDNER]`.

fn main() {
    kuh_output::cef_bundle::main();
}
