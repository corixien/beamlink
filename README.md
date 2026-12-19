# BeamLink

Dateien beliebiger Größe direkt zwischen Windows-PC und Android-Handy übertragen, auch wenn beide in verschiedenen Netzen hängen (z. B. PC im LAN, Handy im Mobilfunk). Gekoppelt wird per QR-Code. Es wird keine Datei auf einem Server gespeichert.

*Send files of any size between a Windows PC and an Android phone across networks. QR pairing, peer-to-peer, no cloud storage.*

> Status: frühe Entwicklung (Meilenstein 3, eigenes Relay über Cloudflare-Tunnel).

## Entwicklung

Voraussetzungen: Rust, Node.js, pnpm, JDK, Android SDK + NDK (nur für Android).

```powershell
pnpm install
pnpm tauri dev
```

Android (Handy per USB-Debugging verbunden):

```powershell
$env:ANDROID_HOME = "C:/Users/Mateo/android-sdk"
$env:NDK_HOME = "C:/Users/Mateo/android-sdk/ndk/29.0.14206865"
pnpm tauri android build --debug --target aarch64 --apk
```

## Architektur

Tauri 2 mit Rust-Kern. Verbindung über iroh (QUIC, Hole-Punching, Relay-Fallback), Dateiübertragung über iroh-blobs. Details in [CLAUDE.md](CLAUDE.md).
