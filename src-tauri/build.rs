fn main() {
    // `desktop_relay`: eingebettetes Relay + Cloudflare-Tunnel. Muss zu den
    // Target-Abhängigkeiten in Cargo.toml passen (alles außer Android/iOS).
    println!("cargo::rustc-check-cfg=cfg(desktop_relay)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os != "android" && os != "ios" {
        println!("cargo::rustc-cfg=desktop_relay");
    }
    tauri_build::build()
}
