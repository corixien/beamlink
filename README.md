# BeamLink

Dateien beliebiger Größe direkt zwischen Windows-PC und Android-Handy übertragen, auch wenn beide in verschiedenen Netzen hängen (z. B. PC im LAN, Handy im Mobilfunk). Gekoppelt wird per QR-Code. Es wird keine Datei auf einem Server gespeichert.

*Send files of any size between a Windows PC and an Android phone across networks. QR pairing, peer-to-peer, no cloud storage.*

> Status: erste nutzbare Version (MVP).

## So funktioniert es

1. BeamLink am PC starten: Es zeigt einen QR-Code.
2. BeamLink auf dem Handy öffnen und den Code scannen.
3. Dateien, Ordner oder Text in beide Richtungen schicken: am PC per Knopf oder Drag & Drop, am Handy per Knopf oder über „Teilen“ in jeder App.

Empfangenes landet im Download-Ordner (Handy: `Download/BeamLink`), Text zusätzlich in der Zwischenablage. Abgebrochene Übertragungen setzen von selbst fort, laufende lassen sich abbrechen. Ohne Aktivität endet die Sitzung nach 5 Minuten.

Außerhalb des gleichen WLANs läuft der Verkehr über ein Relay, das der PC selbst betreibt (Cloudflare-Quick-Tunnel, ohne Konto). Die Daten sind Ende-zu-Ende verschlüsselt.

## Entwicklung

Voraussetzungen: Rust, Node.js, pnpm, JDK, Android SDK + NDK (nur für Android).

```powershell
pnpm install
./scripts/fetch-cloudflared.ps1   # einmalig, lädt den Tunnel-Helfer für Windows
pnpm tauri dev
```

Installer bauen: `pnpm tauri build` (NSIS, `src-tauri/target/release/bundle/nsis/`).

Android (Handy per USB-Debugging verbunden):

```powershell
$env:ANDROID_HOME = "C:/Users/Mateo/android-sdk"
$env:NDK_HOME = "C:/Users/Mateo/android-sdk/ndk/29.0.14206865"
pnpm tauri android build --target aarch64 --apk
```

## Architektur

Tauri 2 mit Rust-Kern. Verbindung über iroh (QUIC, Hole-Punching, Relay-Fallback), Dateiübertragung über iroh-blobs. Details in [CLAUDE.md](CLAUDE.md).
