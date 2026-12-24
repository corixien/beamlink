# BeamLink

Windows- und Android-App, die Dateien beliebiger Größe direkt (P2P) zwischen PC und Handy überträgt, auch über Netzgrenzen hinweg (LAN gegen Mobilfunk). Kopplung per QR-Code (PC zeigt, Handy scannt). Keine Datei liegt je auf einem Server. Kosten: 0 €.

## Stack
- Tauri 2 (Rust-Kern + Web-Frontend), Ziele: Windows und Android (später evtl. macOS/Linux/iOS)
- Verbindung: iroh (QUIC, Hole-Punching, Relay-Fallback), Dateien: iroh-blobs (BLAKE3, fortsetzbar)
- Frontend: React + TypeScript + Vite, Tailwind, Framer Motion, i18n Deutsch/Englisch
- UI (seit 0.3.0, Nutzerwunsch): Material-You-Stil auf Schwarz mit knalligen, kühlen Akzenten (Blau Standard, Cyan, Mint, Rot, Orange). Kein Gelb, kein Lila, keine blassen Google-Töne. Theme Schwarz (Standard)/Hell/System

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

## Netz (Meilenstein 2)
- `src-tauri/src/net.rs`: iroh-Endpoint (`presets::N0`, öffentliche n0-Relays), Geräteschlüssel in `app_data_dir/device.key`, Ticket `beam1` + base64url(postcard(EndpointAddr)) (wird später der QR-Inhalt)
- Bench-Protokoll ALPN `beamlink/bench/1`: bi-Stream, Header 1 Byte Op (1 = Upload, 2 = Download) + u64 Bytes; Upload wird per u64-Ack bestätigt
- Messung: bester Pfad (wartet bis 6 s auf direkten Pfad), danach erzwungenes Relay über temporären Endpoint mit `clear_ip_transports()`
- QUIC-Fenster 2 MiB (iroh-Standard 1,25 MB), siehe Folgerung unten
- CLI-Gegenstelle: `cargo run --release --features cli --bin beamlink-bench -- listen` (in `src-tauri`), Gegentest `... -- run <TICKET> [MB]`
- Tauri-Befehle: `net_info`, `net_bench(ticket, megabytes)`, Event `net-log`
- iroh-Logs der CLI: `RUST_LOG=warn,iroh=info,iroh::socket=debug`; Ticket-Inhalt: `beamlink-bench decode <TICKET>`

## Messergebnisse (19.12.2026, Debug-Builds)
- PC gegen PC (LAN, direkt): ca. 70–130 Mbit/s
- Öffentliches n0-Relay: fest ca. 0,9–1,0 Mbit/s, iroh loggt „relay is rate-limiting this endpoint“. Für große Dateien unbrauchbar, also eigenes Relay nötig, sobald kein Direktpfad entsteht
- S23+ (Mobilfunk LTE, CGNAT 10.x) gegen PC (LAN): kein Direktpfad, nur Relay. Auf dem Handy läuft die VPN-App blockads (`app.pwhs.blockads`), die allen öffentlichen IPv4/IPv6-Verkehr von BeamLink (UID 10454) durch `tun0` leitet. Private Netze nimmt sie aus. Die VPN verschickt UDP neu (anderer Port: lokal 36639, öffentlich 7734), dadurch scheitert das Hole-Punching. BeamLink steht inzwischen in der blockads-Ausnahmeliste (VPN bleibt an)
- S23+ ohne VPN-Umleitung (nur LTE) gegen PC: weiterhin kein Direktpfad, Hole-Punching scheitert jede Minute. Wahrscheinlich hängen beide Seiten hinter Mobilfunk-CGNAT: PC hinter LTE-Router (192.168.8.x, öffentlich 46.114.x / 2a02:3030::/32), Handy 176.0.x / 2a02:3032::/32, beides vermutlich Telefónica/O2. IPv6 kommt auch nicht durch
- Unter Last verliert der gedrosselte Relay-Pfad die Verbindung („Lost connection to relay server: Ping timeout“), die Messung bleibt hängen
- Offen: Ursache von „authentication failed“ bei eingehenden Verbindungen (beide Seiten, häuft sich bei hängender Verbindung)

- Wichtig: Der Internetanschluss des PCs selbst schaffte am 19.12. nur ca. 1,8 Mbit/s down / 1,45 Mbit/s up (Cloudflare-Speedtest). Alle Relay-Messungen über das Internet sind dadurch begrenzt, auch die n0-Werte (die zusätzlich drosseln). Relay-Durchsatz erst mit schnellerem Anschluss neu bewerten
- Cloudflare-Quick-Tunnel (`cloudflared tunnel --url http://localhost:3340`, ohne Konto) funktioniert als Relay-Zugang, wenn `relay_urls = ["https://<name>.trycloudflare.com/"]` in der Relay-Config steht (sonst scheitert der v3-Handshake mit Timeout). Gemessen 0,8 Mbit/s, also durch den Anschluss begrenzt
- Token-Problem beim PC-Relay: iroh schickt das Token nur an Relays aus der eigenen RelayMap. Ein Handy, das die Relay-URL erst aus dem Ticket erfährt, hat kein Token. Für das integrierte PC-Relay daher Zugang per `access.allowlist` der gekoppelten Endpoint-IDs statt Token. Außerdem sollte das Handy das Relay aus dem Ticket als eigenes Home-Relay übernehmen, sonst laufen PC→Handy-Pakete über das n0-Relay

## Folgerung
- Eigenes Relay (iroh-relay) ist Pflicht, die öffentlichen n0-Relays taugen nur zum Verbindungsaufbau. 0-€-Kandidat: Free-Tier-VM mit viel Traffic-Kontingent
- QUIC-Fenster: 8 MiB überfluten ein gedrosseltes Relay (RTT stieg auf 6,8 s), deshalb zurück auf 2 MiB, bis das eigene Relay steht

## Eigenes Relay (Meilenstein 3)
- Standard (0 €, ohne Konto/Karte): Die Desktop-App betreibt ein eingebettetes iroh-relay (`src-tauri/src/relay_host.rs`, nur mit cfg `desktop_relay` = nicht Android/iOS, gesetzt in `build.rs`) und macht es per `cloudflared` Quick-Tunnel erreichbar als `https://<zufall>.trycloudflare.com:8443/` (Cloudflare reicht 8443 durch, unverschlüsseltes HTTP leitet es auf HTTPS um)
- Lokal lauscht das Relay mit selbst erzeugtem Zertifikat (rcgen) auf `127.0.0.1:8443`. Der PC-Endpoint löst den Tunnel-Namen per eigenem `Resolver` auf 127.0.0.1 auf und vertraut dem Zertifikat (`CaTlsConfig::with_extra_roots`), damit er nicht über die Leitung zu sich selbst geht. Ist 8443 belegt, geht der PC über den Tunnel (langsamer)
- Zugang (`PairingAccess`): eigener Endpoint immer; neue Geräte, solange keine Sitzung läuft (PC zeigt den QR-Code, `set_waiting_for_pairing`), danach nur bekannte. Ein Zeitfenster gab es früher (10 Min.) und sperrte das Handy beim späten Scannen aus
- Handy: `Node::adopt_relay` übernimmt beim ersten Kontakt das Nicht-n0-Relay aus dem Ticket (`insert_relay`, n0-Relays entfernen), damit auch PC→Handy darüber läuft
- cloudflared wird gesucht über `BEAMLINK_CLOUDFLARED`, `PATH`, `%ProgramFiles(x86)%\cloudflared` (winget). Fehlt es, oder ist `BEAMLINK_RELAY_URL` gesetzt, arbeitet die App ohne eigenes Relay
- CLI: `beamlink-bench listen --tunnel`
- Alternative mit eigener VM (braucht Konto/Karte): `deploy/relay/` + `BEAMLINK_RELAY_URL`/`BEAMLINK_RELAY_TOKEN` (`net::relay_mode()`)
- Messung 19.12. (Debug, 50 MB): S23+ (WLAN 192.168.86.x) gegen PC (192.168.87.x) über eigenes Relay 16,2 / 9,4 Mbit/s, nur Relay 13,0 / 10,6 Mbit/s (n0 vorher ca. 0,9)
- Offen: Tunnel-URL wechselt bei jedem Start (Ticket/QR neu nötig); Kopplung dauerhaft speichern; Quick-Tunnels sind laut Cloudflare nur für Tests gedacht

## App (MVP, Meilenstein 4)
- `src-tauri/src/engine.rs`: Sitzung (Host = PC zeigt QR, Gast = Handy scannt; neue Kopplung ersetzt alte; 5 Min. Inaktivität beendet, laufende Übertragung hält offen; Gast verbindet sich automatisch neu), Steuerkanal ALPN `beamlink/ctl/1` (postcard-Frames: Hello, Offer, Progress, Received, Text, Ping, Bye), Dateien/Ordner als iroh-blobs-Collection aus `FsStore` (`<Datenordner>/blobs`)
- Senden: Import per `ImportMode::TryReference` (keine Kopie; iroh-blobs löscht externe Dateien nie), Android über abgelöste Dateideskriptoren `fd:<nr>:<größe>:<name>` per `add_stream`. Empfangen: Download mit Wiederholung (setzt fort), Export per `TryReference` (verschieben) in den Download-Ordner, Namen werden bereinigt, nichts wird überschrieben (`name (1).ext`). Blob-Anfragen nur vom gekoppelten Gerät
- `src-tauri/src/lib.rs`: Tauri-Befehle `app_info`, `overview` (Sitzung, Ticket + QR-SVG, Übertragungen), `pair`, `disconnect`, `send_files`, `send_text`, `clear_finished`, `set_download_dir`, `set_language`; Event `beamlink`; empfangener Text landet in der Zwischenablage. Desktop: Tray (Schließen = ausblenden), Autostart mit `--hidden`, Single-Instance. Protokoll `<Datenordner>/beamlink.log` (Stufe über `BEAMLINK_LOG`)
- Download-Ordner: Desktop Standard „Downloads“ (änderbar), Android `/storage/emulated/0/Download/BeamLink`
- Android (`gen/android/.../MainActivity.kt`): JS-Brücke `window.BeamLinkAndroid` (`pickFiles`, `ready`), Teilen-Menü (SEND, SEND_MULTIPLE, Text) → `window.__beamlinkFiles` / `__beamlinkText`; `BeamLinkService` = Vordergrunddienst (dataSync). R8-Keep-Regel für die Brücke in `proguard-rules.pro`. Release-APK lokal mit Debug-Schlüssel signiert
- UI (`src/App.tsx`, `src/i18n.ts`, `src/api.ts`): Tailwind 4, Framer Motion, DE/EN, Hell/Dunkel nach System
- cloudflared wird unter Windows als Sidecar mitgeliefert (`tauri.windows.conf.json`, Datei per `scripts/fetch-cloudflared.ps1` nach `src-tauri/binaries/`, nicht im Repo)
- Tests: `cargo test` (u. a. `tests/transfer.rs`: zwei Engines koppeln, Dateien/Ordner/Text). Gerätetest ohne PC-Fenster: `beamlink-bench host <ordner> --tunnel` (gibt Ticket aus), PC-Gast: `beamlink-bench guest <ticket> <dateien>` (`BEAMLINK_RELAY_ONLY=1` erzwingt Relay)
- adb-Tipps: `MSYS_NO_PATHCONV=1` in Git Bash, Ticket per `adb shell input text`; Protokoll: `adb shell run-as dev.beamlink.app cat beamlink.log`. Simuliertes Teilen per `am start -a SEND` scheitert an fehlender URI-Berechtigung (kein App-Fehler)
- Gerätetest 19.12. (installierte Release-Versionen): Koppeln per Code, Text in beide Richtungen (landet in der Zwischenablage), Dateien PC→Handy (`Download/BeamLink`) und Handy→PC (`Downloads`) mit gleicher Prüfsumme, 5-Min.-Timeout, Vordergrunddienst, Dateiauswahl über die Brücke
- Installieren unter Windows aus Claude heraus nur über ein echtes Terminal (`run_in_terminal`): Aus der App-Shell gestartete Installer landen im virtualisierten `%LOCALAPPDATA%` der Claude-App
- Release-Builds: `pnpm tauri build` (Installer `src-tauri/target/release/bundle/nsis/BeamLink_<version>_x64-setup.exe`, Installation still mit `/S`), `pnpm tauri android build --target aarch64 --apk` (APK `gen/android/app/build/outputs/apk/universal/release/`)

## Robustheit (Version 0.2.0)
- Empfang lädt auf eigener Verbindung (`fetch_once`): 15 s ohne Daten = tot, neu verbinden und fortsetzen. Fortschritt geht über einen Nebentask an den Sender, `Received`/`Cancel` werden wiederholt, bis sie ankommen
- Beide Seiten können abbrechen (`Request::Cancel`, Befehl `cancel_transfer`); Sitzungsende setzt offene Übertragungen auf „Fehlgeschlagen“
- Blob-Speicher mit GC (60 s); externe Dateien (Originale, Empfangenes) löscht iroh-blobs dabei nicht
- UI: Tempo, Restzeit, Prozent (auch beim Vorbereiten), Anzeige Direkt/Relay. Android: Wake-/WiFi-Lock während der Sitzung (`setStatus` der Brücke), Gerätename aus `Settings.Global.device_name`
- BBR3 (noq 1.7) getestet und verworfen: über das Relay um Größenordnungen langsamer
- `tests/slowlink.rs`: lokales Relay hinter gedrosseltem Proxy (Kappen, Funkloch, Abbrechen, Trennen), ohne Internetlast
- `src-tauri/target` wächst schnell auf Dutzende GB → gelegentlich `cargo clean`
- Offen: Tunnel-URL wechselt je Start (fester Name bräuchte Konto + Domain)

## Design und Speicherort (0.3.0)
- Farb-Tokens in `src/App.css`, Theme/Akzent in `src/theme.ts` (localStorage), Android-Statusleiste über Brücke `setDarkBars`
- Logo: `assets/logo/gen.py` erzeugt die SVGs, danach `pnpm tauri icon assets/logo/manifest.json`
- Nach Logo-Wechsel zeigen Windows und One UI das alte Symbol aus dem Cache: Windows `scripts/refresh-icons.ps1` (im echten Terminal). Auf dem S23+ ist ein Theme-Park-Icon-Theme aktiv, das Symbole selbst speichert: Theme dort neu anwenden (Neustart/Neuinstallation hilft nicht)
- Android-Speicherort: Schnellauswahl (Download/BeamLink, Download, Documents/BeamLink) oder Ordnerdialog (`pickFolder` → echter Pfad). Außerhalb von Download/Documents wird `MANAGE_EXTERNAL_STORAGE` angefragt

## Konventionen
- Keine Secrets im Repo (Keystore, Passwörter nur lokal oder als GitHub-Secrets)
- Rust-Logik gehört in `src-tauri`, UI in `src`
