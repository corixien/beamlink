pub mod engine;
pub mod net;
#[cfg(desktop_relay)]
pub mod relay_host;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use engine::{Engine, Peer, Role, SessionView, Source, TransferView};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::OnceCell;

// ---------------------------------------------------------------------------------------
// Zustand und Einstellungen

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Settings {
    /// Eigener Download-Ordner (Desktop); sonst Standard.
    download_dir: Option<String>,
    /// "de", "en" oder leer = Systemsprache.
    language: Option<String>,
}

struct AppState {
    engine: OnceCell<Arc<Engine>>,
    data_dir: PathBuf,
    settings: Mutex<Settings>,
}

impl AppState {
    fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }

    fn save_settings(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&*self.settings.lock().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(self.settings_path(), json).map_err(|e| e.to_string())
    }

    async fn engine(&self) -> Result<&Arc<Engine>, String> {
        self.engine
            .get_or_try_init(|| async {
                let key = net::load_or_create_key(&self.data_dir.join("device.key"))?;
                let node = spawn_node(key).await?;
                let role = if cfg!(mobile) { Role::Guest } else { Role::Host };
                Engine::start(node, &self.data_dir, role, me(&self.data_dir), self.download_dir()).await
            })
            .await
            .map_err(|e| format!("{e:#}"))
    }

    fn download_dir(&self) -> PathBuf {
        if let Some(dir) = self.settings.lock().unwrap().download_dir.clone() {
            return PathBuf::from(dir);
        }
        default_download_dir()
    }
}

fn default_download_dir() -> PathBuf {
    if cfg!(target_os = "android") {
        // Ab Android 11 dürfen Apps hier ohne Berechtigung eigene Dateien anlegen.
        return PathBuf::from("/storage/emulated/0/Download/BeamLink");
    }
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn me(data_dir: &Path) -> Peer {
    if cfg!(target_os = "android") {
        // Der Name aus den Android-Einstellungen (schreibt MainActivity), sonst die Modellbezeichnung.
        let chosen = std::fs::read_to_string(data_dir.join("device_name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let name = chosen
            .or_else(|| {
                ["ro.product.vendor.marketname", "ro.product.marketname", "ro.product.model"].iter().find_map(|prop| {
                    let out = std::process::Command::new("getprop").arg(prop).output().ok()?;
                    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    (!value.is_empty()).then_some(value)
                })
            })
            .unwrap_or_else(|| "Android".into());
        return Peer { name, platform: "android".into() };
    }
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "PC".into());
    Peer { name, platform: std::env::consts::OS.into() }
}

/// Desktop: eigenes Relay über cloudflared, falls vorhanden und kein externes Relay gesetzt ist.
/// Scheitert der Tunnel, geht es ohne eigenes Relay weiter.
async fn spawn_node(key: iroh::SecretKey) -> anyhow::Result<net::Node> {
    #[cfg(desktop_relay)]
    if std::env::var_os("BEAMLINK_RELAY_URL").is_none() && option_env!("BEAMLINK_RELAY_URL").is_none() {
        if let Some(cloudflared) = relay_host::find_cloudflared() {
            match net::Node::spawn_hosting(key.clone(), &cloudflared).await {
                Ok(node) => return Ok(node),
                Err(e) => eprintln!("Eigenes Relay nicht verfügbar: {e:#}"),
            }
        }
    }
    net::Node::spawn(key).await
}

// ---------------------------------------------------------------------------------------
// Befehle

#[derive(Serialize)]
struct AppInfo {
    role: &'static str,
    platform: &'static str,
    device: Peer,
    download_dir: String,
    custom_download_dir: bool,
    language: Option<String>,
    version: &'static str,
}

#[derive(Serialize)]
struct Overview {
    session: SessionView,
    /// Nur beim Host: Ticket und QR-Code (SVG) zum Koppeln.
    ticket: Option<String>,
    qr_svg: Option<String>,
    relay_url: Option<String>,
    relay_hosted: bool,
    transfers: Vec<TransferView>,
}

#[tauri::command]
async fn app_info(state: State<'_, AppState>) -> Result<AppInfo, String> {
    let settings = state.settings.lock().unwrap().clone();
    Ok(AppInfo {
        role: if cfg!(mobile) { "guest" } else { "host" },
        platform: std::env::consts::OS,
        device: me(&state.data_dir),
        download_dir: state.download_dir().display().to_string(),
        custom_download_dir: settings.download_dir.is_some(),
        language: settings.language,
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[tauri::command]
async fn overview(state: State<'_, AppState>) -> Result<Overview, String> {
    let engine = state.engine().await?;
    let session = engine.session_view();
    let info = engine.node().info();
    let (ticket, qr_svg) = if engine.role() == Role::Host && !session.connected {
        let svg = qr_svg(&info.ticket);
        (Some(info.ticket.clone()), Some(svg))
    } else {
        (None, None)
    };
    Ok(Overview {
        session,
        ticket,
        qr_svg,
        relay_url: info.relay_url,
        relay_hosted: info.hosts_relay,
        transfers: engine.transfers(),
    })
}

fn qr_svg(text: &str) -> String {
    use qrcode::{EcLevel, QrCode, render::svg};
    match QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L) {
        Ok(code) => code
            .render::<svg::Color>()
            .min_dimensions(280, 280)
            .quiet_zone(true)
            .dark_color(svg::Color("#020617"))
            .light_color(svg::Color("#ffffff"))
            .build(),
        Err(_) => String::new(),
    }
}

#[tauri::command]
async fn pair(state: State<'_, AppState>, ticket: String) -> Result<SessionView, String> {
    let engine = state.engine().await?;
    engine.pair(ticket.trim()).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn disconnect(state: State<'_, AppState>) -> Result<(), String> {
    state.engine().await?.end_session(true).await;
    Ok(())
}

#[tauri::command]
async fn send_files(state: State<'_, AppState>, paths: Vec<String>) -> Result<u64, String> {
    let engine = state.engine().await?;
    let sources = paths
        .iter()
        .map(|p| Source::parse(p))
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(|e| format!("{e:#}"))?;
    engine.send(sources).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn send_text(state: State<'_, AppState>, text: String) -> Result<(), String> {
    let engine = state.engine().await?;
    engine.send_text(text).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn cancel_transfer(state: State<'_, AppState>, id: u64) -> Result<(), String> {
    state.engine().await?.cancel(id).await;
    Ok(())
}

#[tauri::command]
async fn clear_finished(state: State<'_, AppState>) -> Result<(), String> {
    state.engine().await?.clear_finished();
    Ok(())
}

#[tauri::command]
async fn set_download_dir(state: State<'_, AppState>, dir: Option<String>) -> Result<String, String> {
    if let Some(d) = &dir {
        std::fs::create_dir_all(d).map_err(|e| format!("Ordner geht nicht: {e}"))?;
        // Gleich prüfen, ob wir dort wirklich schreiben dürfen, nicht erst beim Empfang.
        let probe = Path::new(d).join(".beamlink-test");
        std::fs::write(&probe, b"ok").map_err(|e| format!("In den Ordner kann nicht geschrieben werden: {e}"))?;
        let _ = std::fs::remove_file(probe);
    }
    state.settings.lock().unwrap().download_dir = dir;
    state.save_settings()?;
    let resolved = state.download_dir();
    if let Some(engine) = state.engine.get() {
        engine.set_download_dir(resolved.clone());
    }
    Ok(resolved.display().to_string())
}

#[tauri::command]
async fn set_language(state: State<'_, AppState>, language: Option<String>) -> Result<(), String> {
    state.settings.lock().unwrap().language = language;
    state.save_settings()
}

// ---------------------------------------------------------------------------------------
// Start

fn load_settings(data_dir: &Path) -> Settings {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Protokoll nach `<Datenordner>/beamlink.log` (bei jedem Start neu). Stufe über
/// `BEAMLINK_LOG` änderbar, z. B. `BEAMLINK_LOG=iroh=debug`.
fn init_logging(data_dir: &Path) {
    let Ok(file) = std::fs::File::create(data_dir.join("beamlink.log")) else { return };
    let filter = std::env::var("BEAMLINK_LOG")
        .unwrap_or_else(|_| "warn,beamlink_lib=info,iroh_blobs=info,iroh::socket=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
}

/// Leitet Ereignisse des Kerns an die Oberfläche weiter; Text landet zusätzlich in der
/// Zwischenablage.
fn forward_events(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let engine = match state.engine().await {
            Ok(e) => e.clone(),
            Err(e) => {
                let _ = app.emit("beamlink", engine::Event::Log { line: format!("Netzwerk-Start fehlgeschlagen: {e}") });
                return;
            }
        };
        let _ = app.emit("beamlink-ready", ());
        let mut events = engine.subscribe();
        loop {
            match events.recv().await {
                Ok(event) => {
                    if let engine::Event::Text { text, .. } = &event {
                        use tauri_plugin_clipboard_manager::ClipboardExt;
                        let _ = app.clipboard().write_text(text.clone());
                    }
                    let _ = app.emit("beamlink", event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

#[cfg(desktop)]
fn setup_desktop(app: &mut tauri::App) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };

    let show = MenuItem::with_id(app, "show", "BeamLink öffnen", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Beenden", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().expect("App-Icon"))
        .tooltip("BeamLink")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;

    // Per Autostart gestartet: nur im Tray bleiben.
    if std::env::args().any(|a| a == "--hidden") {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
    }
    Ok(())
}

#[cfg(desktop)]
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                Some(vec!["--hidden"]),
            ));
    }
    #[cfg(mobile)]
    {
        builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    }

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            init_logging(&data_dir);
            let settings = load_settings(&data_dir);
            app.manage(AppState { engine: OnceCell::new(), data_dir, settings: Mutex::new(settings) });
            #[cfg(desktop)]
            setup_desktop(app)?;
            forward_events(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Schließen = in den Tray (Desktop); Beenden über das Tray-Menü.
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(mobile)]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            overview,
            pair,
            disconnect,
            send_files,
            send_text,
            cancel_transfer,
            clear_finished,
            set_download_dir,
            set_language,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
