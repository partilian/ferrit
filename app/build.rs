use std::{env, fs, path::Path};

fn main() {
    tauri_build::build();
    // Tauri puts this file next to the program. Ferrit carries it inside, see src/loader.rs.
    if env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") && env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu") {
        let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
        let name = "WebView2Loader.dll";
        let found = Path::new(&out).ancestors().skip(1).map(|folder| folder.join(name)).find(|file| file.exists());
        fs::copy(found.expect("Tauri has not provided WebView2Loader.dll"), Path::new(&out).join(name)).expect("WebView2Loader.dll cannot be copied");
    }
}
