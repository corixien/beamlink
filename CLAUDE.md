# BeamLink

Windows- und Android-App, die Dateien beliebiger Größe direkt (P2P) zwischen PC und Handy überträgt, auch über Netzgrenzen hinweg (LAN gegen Mobilfunk). Kopplung per QR-Code (PC zeigt, Handy scannt). Keine Datei liegt je auf einem Server. Kosten: 0 €.

## Stack
- Tauri 2 (Rust-Kern + Web-Frontend), Ziele: Windows und Android (später evtl. macOS/Linux/iOS)
- Verbindung: iroh (QUIC, Hole-Punching, Relay-Fallback), Dateien: iroh-blobs (BLAKE3, fortsetzbar)
- Frontend: React + TypeScript + Vite, Tailwind, Framer Motion, i18n Deutsch/Englisch
- UI: futuristisch-dunkel mit Glow, Cyan-Akzent, Hell/Dunkel nach System

## Entscheidungen (Spec)
- Kopplung: pro Gerät eine aktive Verbindung, neuer Scan ersetzt die alte, Sitzung endet nach 5 Min Inaktivität (laufende Übertragung hält sie offen)
- Beide Geräte müssen gleichzeitig online sein, kein Cloud-Zwischenspeicher
- Kein Annehmen-Dialog (gekoppelt = vertraut), Standardordner Downloads, in Settings änderbar
- Automatisches Fortsetzen nach Verbindungsabbruch
- MVP: mehrere Dateien/Ordner, Android-Teilen-Menü, Drag & Drop am PC, Text/Zwischenablage, Android-Vordergrunddienst, Windows-Tray + optionaler Autostart
- Nicht Teil: Konten/Login, Cloud-Speicher, mehrere Geräte gleichzeitig, Chat/Verlauf-Sync

## Risiken (früh testen)
1. Durchsatz über öffentliche n0-Relays (bei CGNAT kein Hole-Punching), evtl. eigenes Relay nötig
2. Tauri-Android: Share-Target mit mehreren Dateien, Kamera + Vordergrunddienst

## Befehle (PowerShell/Bash im Projektordner)
- `pnpm install`
- `pnpm tauri dev` (Desktop)
- Android-Umgebung: `ANDROID_HOME`/`ANDROID_SDK_ROOT` = `C:/Users/Mateo/android-sdk`, `NDK_HOME` = `.../ndk/29.0.14206865`
- `pnpm tauri android build --debug --target aarch64 --apk`
- Handy per ADB: `adb -s R5CW60TH73W ...` (zweites Gerät `emulator-5562` ist offline, ignorieren)

## Konventionen
- Keine Secrets im Repo (Keystore, Passwörter nur lokal oder als GitHub-Secrets)
- Rust-Logik gehört in `src-tauri`, UI in `src`
