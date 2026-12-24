//! Netzwerk-Kern von BeamLink: Endpoint, Relay-Wahl, Tickets und Bench-Protokoll.
//!
//! Ein iroh-Endpoint pro Gerät, ein kompaktes Ticket zum Koppeln (später als QR-Code)
//! und ein kleines Bench-Protokoll, mit dem wir den Durchsatz über den besten Pfad
//! (meist direkt per Hole-Punching) und über einen erzwungenen Relay-Pfad messen.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use data_encoding::BASE64URL_NOPAD;
use iroh::{
    Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, SecretKey,
    address_lookup::MemoryLookup,
    endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, VarInt, presets},
    protocol::{AcceptError, ProtocolHandler, Router, RouterBuilder},
};
use serde::Serialize;
use tokio::sync::broadcast;

/// ALPN des Bench-Protokolls.
pub const BENCH_ALPN: &[u8] = b"beamlink/bench/1";
/// Präfix der Tickets, damit wir alte oder fremde Codes erkennen.
const TICKET_PREFIX: &str = "beam1";

const OP_UPLOAD: u8 = 1;
const OP_DOWNLOAD: u8 = 2;
const CHUNK: usize = 256 * 1024;
/// Wie lange wir nach dem Verbindungsaufbau auf einen direkten Pfad warten.
const DIRECT_WAIT: Duration = Duration::from_secs(6);

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{e:#}")
}

/// Etwas größeres Fenster als der iroh-Standard (1,25 MB): 2 MiB reichen für ~80 Mbit/s
/// bei 200 ms RTT. 8 MiB haben das gedrosselte n0-Relay überflutet (RTT 6,8 s,
/// Ping-Timeouts), daher erst mit eigenem Relay wieder erhöhen.
fn transport_config() -> QuicTransportConfig {
    let window: u32 = 2 * 1024 * 1024;
    QuicTransportConfig::builder()
        .stream_receive_window(VarInt::from_u32(window))
        .send_window(window as u64 * 2)
        .build()
}

/// Welches Relay wir nutzen. Eigenes Relay über `BEAMLINK_RELAY_URL` (+ optional
/// `BEAMLINK_RELAY_TOKEN`), zur Laufzeit gesetzt (CLI) oder beim Build eingebacken (App).
/// Ohne Angabe: öffentliche n0-Relays (gedrosselt auf ~1 Mbit/s, nur zum Testen).
pub fn relay_mode() -> Result<RelayMode> {
    let url = std::env::var("BEAMLINK_RELAY_URL")
        .ok()
        .or_else(|| option_env!("BEAMLINK_RELAY_URL").map(str::to_owned))
        .filter(|u| !u.trim().is_empty());
    let Some(url) = url else {
        return Ok(RelayMode::Default);
    };
    let url: RelayUrl = url.trim().parse().context("BEAMLINK_RELAY_URL ist keine gültige URL")?;
    let token = std::env::var("BEAMLINK_RELAY_TOKEN")
        .ok()
        .or_else(|| option_env!("BEAMLINK_RELAY_TOKEN").map(str::to_owned))
        .filter(|t| !t.is_empty());
    let mut map = RelayMap::from_iter([url]);
    if let Some(token) = token {
        map = map.with_auth_token(token);
    }
    Ok(RelayMode::Custom(map))
}

/// Lädt den geheimen Schlüssel des Geräts oder legt ihn beim ersten Start an.
/// So bleibt die Endpoint-ID (und damit eine Kopplung) über Neustarts gleich.
pub fn load_or_create_key(path: &Path) -> Result<SecretKey> {
    if let Ok(text) = std::fs::read_to_string(path) {
        let bytes = data_encoding::HEXLOWER
            .decode(text.trim().as_bytes())
            .context("Schlüsseldatei ist beschädigt")?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow!("Schlüsseldatei hat die falsche Länge"))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, data_encoding::HEXLOWER.encode(&key.to_bytes()))?;
    Ok(key)
}

pub fn encode_ticket(addr: &EndpointAddr) -> String {
    let bytes = postcard::to_stdvec(addr).expect("EndpointAddr ist serialisierbar");
    format!("{TICKET_PREFIX}{}", BASE64URL_NOPAD.encode(&bytes))
}

pub fn decode_ticket(ticket: &str) -> Result<EndpointAddr> {
    let body = ticket
        .trim()
        .strip_prefix(TICKET_PREFIX)
        .context("Kein BeamLink-Ticket (Präfix fehlt)")?;
    let bytes = BASE64URL_NOPAD
        .decode(body.as_bytes())
        .context("Ticket ist nicht gültig kodiert")?;
    postcard::from_bytes(&bytes).context("Ticket lässt sich nicht lesen")
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeInfo {
    pub endpoint_id: String,
    pub ticket: String,
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<String>,
    /// Betreibt dieses Gerät ein eigenes Relay (Tunnel)?
    pub hosts_relay: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathRun {
    /// "direct", "relay" oder "unknown": der Pfad, der am Ende der Messung gewählt war.
    pub path_kind: String,
    pub remote_addr: String,
    /// Wurde während der Verbindung jemals ein direkter Pfad gewählt?
    pub saw_direct: bool,
    pub rtt_ms: f64,
    pub connect_ms: f64,
    pub bytes: u64,
    pub upload_mbps: f64,
    pub download_mbps: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub best: Option<PathRun>,
    pub best_error: Option<String>,
    pub relay: Option<PathRun>,
    pub relay_error: Option<String>,
}

/// Der laufende Netzwerkknoten eines Geräts.
#[derive(Clone)]
pub struct Node {
    endpoint: Endpoint,
    log: broadcast::Sender<String>,
    /// Relays, die dieser Endpoint gerade kennt (iroh gibt seine RelayMap nicht heraus).
    relays: Arc<std::sync::Mutex<Vec<RelayUrl>>>,
    #[cfg(desktop_relay)]
    relay_host: Option<Arc<crate::relay_host::RelayHost>>,
    /// Bekannte Adressen von Gegenstellen (z. B. aus Tickets oder Hello-Nachrichten).
    lookup: MemoryLookup,
    router: Arc<std::sync::OnceLock<Router>>,
}

impl Node {
    /// Knoten mit dem über `relay_mode()` gewählten Relay (n0 oder `BEAMLINK_RELAY_URL`).
    pub async fn spawn(secret: SecretKey) -> Result<Self> {
        let mode = relay_mode()?;
        let mut builder = Endpoint::builder(presets::N0).relay_mode(mode.clone());
        // Nur für Tests: keine direkten Pfade, alles über das Relay.
        if std::env::var_os("BEAMLINK_RELAY_ONLY").is_some() {
            builder = builder.clear_ip_transports();
        }
        Self::finish(builder, secret, mode.relay_map().urls(), |_| {}).await
    }

    /// Desktop: eigenes Relay hinter einem Cloudflare-Quick-Tunnel betreiben und nutzen.
    #[cfg(desktop_relay)]
    pub async fn spawn_hosting(secret: SecretKey, cloudflared: &Path) -> Result<Self> {
        let host = Arc::new(crate::relay_host::RelayHost::start(cloudflared, secret.public()).await?);
        let mut builder = Endpoint::builder(presets::N0)
            .relay_mode(RelayMode::Custom(RelayMap::from_iter([host.url.clone()])));
        if let Some(dns) = host.dns_resolver() {
            builder = builder.dns_resolver(dns).ca_tls_config(host.ca_tls_config());
        }
        let urls = vec![host.url.clone()];
        Self::finish(builder, secret, urls, move |node| node.relay_host = Some(host)).await
    }

    async fn finish(
        builder: iroh::endpoint::Builder,
        secret: SecretKey,
        relays: Vec<RelayUrl>,
        configure: impl FnOnce(&mut Self),
    ) -> Result<Self> {
        let lookup = MemoryLookup::new();
        let endpoint = builder
            .address_lookup(lookup.clone())
            .secret_key(secret)
            .transport_config(transport_config())
            .bind()
            .await
            .map_err(err)?;
        // Auf das Home-Relay warten, damit das Ticket eine Relay-URL enthält.
        let _ = tokio::time::timeout(Duration::from_secs(10), endpoint.online()).await;

        let (log, _) = broadcast::channel(256);
        let mut node = Self {
            endpoint,
            log,
            relays: Arc::new(std::sync::Mutex::new(relays)),
            #[cfg(desktop_relay)]
            relay_host: None,
            lookup,
            router: Arc::new(std::sync::OnceLock::new()),
        };
        configure(&mut node);
        Ok(node)
    }

    pub fn subscribe_log(&self) -> broadcast::Receiver<String> {
        self.log.subscribe()
    }

    pub fn log(&self, line: impl Into<String>) {
        let _ = self.log.send(line.into());
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Merkt sich die Adresse einer Gegenstelle, damit Verbindungen per ID klappen.
    pub fn remember(&self, addr: EndpointAddr) {
        self.lookup.add_endpoint_info(addr);
    }

    /// Startet den Router mit dem Bench-Protokoll und weiteren Protokollen. Nur einmal.
    pub fn start_router(&self, extra: impl FnOnce(RouterBuilder) -> RouterBuilder) {
        let builder = Router::builder(self.endpoint.clone())
            .accept(BENCH_ALPN, BenchHandler { log: self.log.clone() });
        let router = extra(builder).spawn();
        if self.router.set(router).is_err() {
            self.log("Router lief bereits");
        }
    }

    /// Betreibt dieser Knoten ein eigenes Relay?
    pub fn hosts_relay(&self) -> bool {
        #[cfg(desktop_relay)]
        return self.relay_host.is_some();
        #[cfg(not(desktop_relay))]
        false
    }

    /// Lässt das eigene Relay neue Geräte zu (`true`, solange auf eine Kopplung gewartet wird).
    pub fn set_waiting_for_pairing(&self, waiting: bool) {
        #[cfg(desktop_relay)]
        if let Some(host) = &self.relay_host {
            host.access.set_waiting(waiting);
        }
        #[cfg(not(desktop_relay))]
        let _ = waiting;
    }

    /// Infos fürs Ticket.
    pub fn info(&self) -> NodeInfo {
        let addr = self.endpoint.addr();
        NodeInfo {
            endpoint_id: self.endpoint.id().to_string(),
            ticket: encode_ticket(&addr),
            relay_url: addr.relay_urls().next().map(|u| u.to_string()),
            direct_addrs: addr.ip_addrs().map(|a| a.to_string()).collect(),
            hosts_relay: self.hosts_relay(),
        }
    }

    /// Übernimmt das Relay der Gegenstelle als eigenes Relay, wenn sie ein eigenes betreibt
    /// (also kein n0-Relay nutzt). Dann laufen beide Richtungen über dieses Relay statt über
    /// die gedrosselten öffentlichen.
    pub async fn adopt_relay(&self, remote: &EndpointAddr) -> Result<()> {
        if self.hosts_relay() {
            return Ok(());
        }
        let n0: Vec<RelayUrl> = RelayMode::Default.relay_map().urls();
        let Some(theirs) = remote.relay_urls().find(|u| !n0.contains(u)).cloned() else {
            return Ok(());
        };
        let current = self.relays.lock().unwrap().clone();
        if current == [theirs.clone()] {
            return Ok(());
        }
        self.endpoint
            .insert_relay(theirs.clone(), Arc::new(iroh::RelayConfig::new(theirs.clone(), None)))
            .await;
        for url in current.iter().filter(|u| **u != theirs) {
            self.endpoint.remove_relay(url).await;
        }
        *self.relays.lock().unwrap() = vec![theirs.clone()];
        let _ = self.log.send(format!("Nutze das Relay der Gegenstelle: {theirs}"));
        let _ = tokio::time::timeout(Duration::from_secs(10), self.endpoint.online()).await;
        Ok(())
    }

    /// Misst Upload und Download über den besten Pfad und danach über einen
    /// erzwungenen Relay-Pfad (eigener Endpoint ohne IP-Transporte).
    pub async fn bench(&self, ticket: &str, bytes: u64) -> Result<BenchReport> {
        let remote = decode_ticket(ticket)?;
        if remote.id == self.endpoint.id() {
            bail!("Das ist das Ticket dieses Geräts");
        }
        self.adopt_relay(&remote).await?;

        let (best, best_error) = match run_bench(&self.endpoint, remote.clone(), bytes, true).await
        {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };

        let relays = self.relays.lock().unwrap().clone();
        let (relay, relay_error) = match relay_bench(remote, bytes, relays).await {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };

        Ok(BenchReport {
            best,
            best_error,
            relay,
            relay_error,
        })
    }

    pub async fn shutdown(&self) {
        match self.router.get() {
            Some(router) => {
                let _ = router.shutdown().await;
            }
            None => self.endpoint.close().await,
        }
    }
}

async fn relay_bench(mut remote: EndpointAddr, bytes: u64, relays: Vec<RelayUrl>) -> Result<PathRun> {
    remote.addrs.retain(|a| a.is_relay());
    if remote.addrs.is_empty() {
        bail!("Ticket enthält keine Relay-URL");
    }
    // Gleiche Relays wie der Hauptknoten, damit beide Richtungen denselben Weg nehmen.
    let mode = match relay_mode()? {
        RelayMode::Custom(map) => RelayMode::Custom(map),
        _ => RelayMode::Custom(RelayMap::from_iter(relays)),
    };
    let ep = Endpoint::builder(presets::N0)
        .relay_mode(mode)
        .clear_ip_transports()
        .transport_config(transport_config())
        .bind()
        .await
        .map_err(err)?;
    tokio::time::timeout(Duration::from_secs(15), ep.online())
        .await
        .context("Relay nicht erreichbar")?;
    let res = run_bench(&ep, remote, bytes, false).await;
    ep.close().await;
    res
}

/// "direct" oder "relay" – der Pfad, über den gerade gesendet wird.
pub fn path_kind(conn: &Connection) -> Option<String> {
    let kind = selected_path(conn).0;
    (kind != "unknown").then_some(kind)
}

fn selected_path(conn: &Connection) -> (String, String, f64) {
    let paths = conn.paths();
    match paths.iter().find(|p| p.is_selected()) {
        Some(p) => {
            let kind = if p.is_ip() { "direct" } else { "relay" };
            (
                kind.to_string(),
                format!("{:?}", p.remote_addr()),
                p.rtt().as_secs_f64() * 1000.0,
            )
        }
        None => ("unknown".into(), String::new(), 0.0),
    }
}

async fn run_bench(
    ep: &Endpoint,
    remote: EndpointAddr,
    bytes: u64,
    wait_direct: bool,
) -> Result<PathRun> {
    let t0 = Instant::now();
    let conn = tokio::time::timeout(Duration::from_secs(20), ep.connect(remote, BENCH_ALPN))
        .await
        .context("Zeitüberschreitung beim Verbinden")?
        .map_err(err)?;
    let connect_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut saw_direct = false;
    if wait_direct {
        let mut stream = conn.paths_stream();
        saw_direct = tokio::time::timeout(
            DIRECT_WAIT,
            stream.wait_any(|p| p.is_ip() && p.is_selected()),
        )
        .await
        .ok()
        .flatten()
        .is_some();
    }

    let upload_mbps = upload(&conn, bytes).await.context("Upload")?;
    let download_mbps = download(&conn, bytes).await.context("Download")?;
    let (path_kind, remote_addr, rtt_ms) = selected_path(&conn);
    saw_direct |= path_kind == "direct";
    conn.close(VarInt::from_u32(0), b"done");

    Ok(PathRun {
        path_kind,
        remote_addr,
        saw_direct,
        rtt_ms,
        connect_ms,
        bytes,
        upload_mbps,
        download_mbps,
    })
}

fn mbps(bytes: u64, elapsed: Duration) -> f64 {
    bytes as f64 * 8.0 / elapsed.as_secs_f64().max(1e-9) / 1e6
}

async fn upload(conn: &Connection, bytes: u64) -> Result<f64> {
    let (mut send, mut recv) = conn.open_bi().await.map_err(err)?;
    let start = Instant::now();
    write_header(&mut send, OP_UPLOAD, bytes).await?;
    send_zeros(&mut send, bytes).await?;
    send.finish().map_err(err)?;
    // Die Gegenseite bestätigt erst, wenn alles angekommen ist.
    let mut ack = [0u8; 8];
    recv.read_exact(&mut ack).await.map_err(err)?;
    let received = u64::from_be_bytes(ack);
    if received != bytes {
        bail!("Gegenseite meldet {received} statt {bytes} Bytes");
    }
    Ok(mbps(bytes, start.elapsed()))
}

async fn download(conn: &Connection, bytes: u64) -> Result<f64> {
    let (mut send, mut recv) = conn.open_bi().await.map_err(err)?;
    let start = Instant::now();
    write_header(&mut send, OP_DOWNLOAD, bytes).await?;
    send.finish().map_err(err)?;
    let received = drain(&mut recv).await?;
    if received != bytes {
        bail!("{received} statt {bytes} Bytes empfangen");
    }
    Ok(mbps(bytes, start.elapsed()))
}

async fn write_header(send: &mut SendStream, op: u8, bytes: u64) -> Result<()> {
    let mut header = [0u8; 9];
    header[0] = op;
    header[1..].copy_from_slice(&bytes.to_be_bytes());
    send.write_all(&header).await.map_err(err)
}

async fn send_zeros(send: &mut SendStream, bytes: u64) -> Result<()> {
    let chunk = Bytes::from(vec![0u8; CHUNK]);
    let mut left = bytes;
    while left > 0 {
        let n = left.min(CHUNK as u64) as usize;
        send.write_chunk(chunk.slice(..n)).await.map_err(err)?;
        left -= n as u64;
    }
    Ok(())
}

async fn drain(recv: &mut RecvStream) -> Result<u64> {
    let mut total = 0u64;
    while let Some(chunk) = recv.read_chunk(CHUNK).await.map_err(err)? {
        total += chunk.len() as u64;
    }
    Ok(total)
}

#[derive(Debug, Clone)]
struct BenchHandler {
    log: broadcast::Sender<String>,
}

impl ProtocolHandler for BenchHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let log = self.log.clone();
        let peer = conn.remote_id().fmt_short().to_string();
        let _ = log.send(format!("Verbunden mit {peer}"));
        while let Ok((send, recv)) = conn.accept_bi().await {
            let log = log.clone();
            let peer = peer.clone();
            let path = selected_path(&conn).0;
            tokio::spawn(async move {
                match serve_stream(send, recv).await {
                    Ok((op, bytes, elapsed)) => {
                        let dir = if op == OP_UPLOAD { "empfangen" } else { "gesendet" };
                        let _ = log.send(format!(
                            "{peer}: {:.1} MB {dir} über {path}, {:.1} Mbit/s",
                            bytes as f64 / 1e6,
                            mbps(bytes, elapsed)
                        ));
                    }
                    Err(e) => {
                        let _ = log.send(format!("{peer}: Stream-Fehler: {e:#}"));
                    }
                }
            });
        }
        let _ = log.send(format!("Verbindung zu {peer} beendet"));
        Ok(())
    }
}

async fn serve_stream(mut send: SendStream, mut recv: RecvStream) -> Result<(u8, u64, Duration)> {
    let mut header = [0u8; 9];
    recv.read_exact(&mut header).await.map_err(err)?;
    let op = header[0];
    let bytes = u64::from_be_bytes(header[1..].try_into().unwrap());
    let start = Instant::now();
    match op {
        OP_UPLOAD => {
            let received = drain(&mut recv).await?;
            send.write_all(&received.to_be_bytes()).await.map_err(err)?;
            send.finish().map_err(err)?;
            // Warten, bis die Bestätigung beim Gegenüber angekommen ist.
            let _ = send.stopped().await;
            Ok((op, received, start.elapsed()))
        }
        OP_DOWNLOAD => {
            send_zeros(&mut send, bytes).await?;
            send.finish().map_err(err)?;
            let _ = send.stopped().await;
            Ok((op, bytes, start.elapsed()))
        }
        other => bail!("Unbekannte Operation {other}"),
    }
}
