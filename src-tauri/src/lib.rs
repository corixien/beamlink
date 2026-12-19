pub mod engine;
pub mod net;
#[cfg(desktop_relay)]
pub mod relay_host;

use std::path::PathBuf;

use tauri::{Emitter, Manager, State};
use tokio::sync::OnceCell;

/// Der Netzwerkknoten wird beim Start im Hintergrund hochgefahren; Befehle
/// warten bei Bedarf, bis er bereit ist.
struct NetState {
    node: OnceCell<net::Node>,
    key_path: PathBuf,
}

impl NetState {
    async fn node(&self) -> Result<&net::Node, String> {
        self.node
            .get_or_try_init(|| async {
                let key = net::load_or_create_key(&self.key_path)?;
                spawn_node(key).await
            })
            .await
            .map_err(|e| format!("{e:#}"))
    }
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

#[tauri::command]
async fn net_info(state: State<'_, NetState>) -> Result<net::NodeInfo, String> {
    Ok(state.node().await?.info())
}

#[tauri::command]
async fn net_bench(
    state: State<'_, NetState>,
    ticket: String,
    megabytes: u64,
) -> Result<net::BenchReport, String> {
    let bytes = megabytes.clamp(1, 4096) * 1_000_000;
    state
        .node()
        .await?
        .bench(&ticket, bytes)
        .await
        .map_err(|e| format!("{e:#}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let key_path = app.path().app_data_dir()?.join("device.key");
            app.manage(NetState {
                node: OnceCell::new(),
                key_path,
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<NetState>();
                match state.node().await {
                    Ok(node) => {
                        let mut log = node.subscribe_log();
                        while let Ok(line) = log.recv().await {
                            let _ = handle.emit("net-log", line);
                        }
                    }
                    Err(e) => {
                        let _ = handle.emit("net-log", format!("Netzwerk-Start fehlgeschlagen: {e}"));
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![net_info, net_bench])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
