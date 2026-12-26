//! Build-Skript: kompiliert die DeckLink-C++-Brücke (macOS/Linux), wenn das Feature `decklink-sdk` aktiv ist
//! und das Blackmagic SDK 16.0 (nur Include-Header) gefunden wird: `DECKLINK_SDK_DIR` oder
//! `third_party/decklink-sdk-16.0` im kuhplay-Repo. Windows braucht keinen C++-Build (COM in Rust).

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/decklink_bridge.cpp");
    println!("cargo:rerun-if-env-changed=DECKLINK_SDK_DIR");
    if std::env::var_os("CARGO_FEATURE_DECKLINK_SDK").is_none() {
        return;
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        return;
    }
    let plat = if target_os == "macos" {
        "macos"
    } else {
        "linux"
    };
    let sdk = std::env::var_os("DECKLINK_SDK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("../../third_party/decklink-sdk-16.0")
        });
    let inc = sdk.join(plat).join("include");
    if !inc.join("DeckLinkAPI.h").exists() {
        println!(
            "cargo:warning=decklink-sdk aktiv, aber SDK fehlt unter {} – nativer Pfad deaktiviert",
            inc.display()
        );
        return;
    }
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(&inc)
        .file("src/decklink_bridge.cpp")
        .file(inc.join("DeckLinkAPIDispatch.cpp"));
    if target_os == "macos" {
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    } else {
        println!("cargo:rustc-link-lib=dylib=dl");
        println!("cargo:rustc-link-lib=dylib=pthread");
    }
    build.compile("kuhplay_decklink_bridge");
    println!("cargo:rerun-if-changed={}", inc.display());
}
