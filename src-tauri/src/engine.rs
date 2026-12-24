//! BeamLink-Kern: Sitzung, Steuerkanal und Übertragungen.
//!
//! Ablauf: Der PC zeigt sein Ticket als QR-Code. Das Handy scannt es, verbindet sich über
//! den Steuerkanal ([`CTL_ALPN`]) und schickt `Hello`. Damit steht die Sitzung (pro Gerät
//! eine; ein neuer Scan ersetzt die alte). Beide Seiten können dann Dateien, Ordner und
//! Text schicken. Dateien gehen über iroh-blobs: Der Sender nimmt sie in seinen Speicher
//! auf (ohne Kopie, wo möglich), baut eine Collection und bietet deren Hash an; der
//! Empfänger lädt sie (fortsetzbar, BLAKE3-geprüft) und legt sie in seinem Download-Ordner
//! ab. Ohne Aktivität endet die Sitzung nach 5 Minuten; eine laufende Übertragung hält
//! sie offen.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
#[cfg(unix)]
use bytes::Bytes;
use iroh::{
    EndpointAddr, EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
};
use iroh_blobs::{
    BlobFormat, BlobsProtocol, Hash, HashAndFormat,
    api::{
        Store, TempTag,
        blobs::{AddPathOptions, AddProgressItem, ExportMode, ExportOptions, ImportMode},
        remote::GetProgressItem,
    },
    format::collection::Collection,
    provider::events::{AbortReason, ConnectMode, EventMask, EventSender, ProviderMessage},
    store::{GcConfig, fs::FsStore, fs::options::Options as StoreOptions},
};
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::net::{self, Node};

/// ALPN des Steuerkanals.
pub const CTL_ALPN: &[u8] = b"beamlink/ctl/1";
/// Sitzung endet nach so langer Inaktivität (laufende Übertragungen zählen als aktiv).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const KEEPALIVE: Duration = Duration::from_secs(20);
const MAX_FRAME: usize = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Kommt so lange nichts an, gilt die Verbindung als tot und wird neu aufgebaut.
const STALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Höchstens so oft wird der Fortschritt an die Oberfläche gemeldet.
const EMIT_EVERY: Duration = Duration::from_millis(150);
/// So oft räumt der Blob-Speicher Daten weg, die kein Transfer mehr braucht.
const GC_INTERVAL: Duration = Duration::from_secs(60);
const CANCELLED: &str = "Abgebrochen";

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{e:#}")
}

// ---------------------------------------------------------------------------------------
// Protokoll

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    pub platform: String,
}

#[derive(Debug, Serialize, Deserialize)]
enum Request {
    /// Erste Nachricht des Handys. `addr` hilft dem PC, das Handy später zu erreichen.
    Hello { peer: Peer, addr: EndpointAddr },
    /// Dateien liegen bereit: Collection-Hash, Anzeigename, Anzahl, Gesamtgröße.
    Offer { hash: Hash, label: String, files: u32, bytes: u64 },
    /// Empfänger meldet Fortschritt (für die Anzeige beim Sender).
    Progress { hash: Hash, done: u64 },
    /// Empfänger hat alles gespeichert; der Sender darf seine Kopie freigeben.
    Received { hash: Hash },
    Text { text: String },
    Ping,
    Bye,
    /// Eine Seite hat die Übertragung abgebrochen (oder konnte sie nicht speichern).
    Cancel { hash: Hash },
}

#[derive(Debug, Serialize, Deserialize)]
enum Response {
    Welcome { peer: Peer },
    Ok,
    Error { message: String },
}

async fn write_frame<T: Serialize>(send: &mut SendStream, value: &T) -> Result<()> {
    let buf = postcard::to_stdvec(value)?;
    send.write_all(&(buf.len() as u32).to_be_bytes()).await.map_err(err)?;
    send.write_all(&buf).await.map_err(err)?;
    Ok(())
}

async fn read_frame<T: for<'de> Deserialize<'de>>(recv: &mut RecvStream) -> Result<T> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await.map_err(err)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        bail!("Nachricht zu groß");
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await.map_err(err)?;
    Ok(postcard::from_bytes(&buf)?)
}

async fn request(conn: &Connection, req: &Request) -> Result<Response> {
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        let (mut send, mut recv) = conn.open_bi().await.map_err(err)?;
        write_frame(&mut send, req).await?;
        send.finish().map_err(err)?;
        read_frame(&mut recv).await
    })
    .await
    .context("Gegenstelle antwortet nicht")?
}

// ---------------------------------------------------------------------------------------
// Ereignisse für die Oberfläche

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Session { state: SessionView },
    Transfer { transfer: TransferView },
    Text { from: String, text: String },
    Log { line: String },
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SessionView {
    pub connected: bool,
    pub peer: Option<Peer>,
    /// Verbindung gerade unterbrochen (wird automatisch wiederhergestellt).
    pub reconnecting: bool,
    /// Weg zur Gegenstelle: "direct" (schnell) oder "relay".
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Preparing,
    Waiting,
    Running,
    Retrying,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferView {
    pub id: u64,
    pub direction: Direction,
    pub label: String,
    pub files: u32,
    pub bytes: u64,
    pub done: u64,
    pub state: TransferState,
    pub error: Option<String>,
    /// Empfangen: Ordner bzw. Datei, wo es gelandet ist.
    pub saved_to: Option<String>,
}

// ---------------------------------------------------------------------------------------
// Quellen für den Versand

/// Eine Datei-Quelle: Pfad (Desktop) oder offener Dateideskriptor (Android, aus dem
/// Teilen-Menü oder der Dateiauswahl; Kotlin liefert `fd:<nr>:<größe>:<name>`).
#[derive(Debug, Clone)]
pub enum Source {
    Path(PathBuf),
    #[cfg(unix)]
    Fd { fd: i32, size: u64, name: String },
}

impl Source {
    pub fn parse(s: &str) -> Result<Self> {
        if let Some(rest) = s.strip_prefix("fd:") {
            #[cfg(unix)]
            {
                let mut parts = rest.splitn(3, ':');
                let fd = parts.next().context("fd fehlt")?.parse()?;
                let size = parts.next().context("Größe fehlt")?.parse().unwrap_or(0);
                let name = parts.next().unwrap_or("Datei").to_string();
                return Ok(Source::Fd { fd, size, name });
            }
            #[cfg(not(unix))]
            {
                let _ = rest;
                bail!("Dateideskriptoren gibt es nur auf Android");
            }
        }
        Ok(Source::Path(PathBuf::from(s)))
    }
}

/// Eine einzelne aufzunehmende Datei mit ihrem Namen in der Collection.
enum Item {
    Path { path: PathBuf, name: String, size: u64 },
    #[cfg(unix)]
    Fd { fd: i32, name: String, size: u64 },
}

fn collect_items(sources: &[Source]) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for source in sources {
        match source {
            Source::Path(path) => {
                let meta = std::fs::metadata(path).with_context(|| format!("{} fehlt", path.display()))?;
                let base = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Datei".into());
                if meta.is_dir() {
                    walk_dir(path, &base, &mut items)?;
                } else {
                    items.push(Item::Path { path: path.clone(), name: base, size: meta.len() });
                }
            }
            #[cfg(unix)]
            Source::Fd { fd, size, name } => items.push(Item::Fd { fd: *fd, name: name.clone(), size: *size }),
        }
    }
    if items.is_empty() {
        bail!("Keine Dateien ausgewählt");
    }
    Ok(items)
}

fn walk_dir(dir: &Path, prefix: &str, items: &mut Vec<Item>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            walk_dir(&entry.path(), &name, items)?;
        } else if ty.is_file() {
            let size = entry.metadata()?.len();
            items.push(Item::Path { path: entry.path(), name, size });
        }
    }
    Ok(())
}

/// Macht aus einem Namen aus der Collection einen sicheren relativen Pfad.
pub fn safe_relative_path(name: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        let cleaned: String = part
            .chars()
            .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
            .collect();
        let cleaned = cleaned.trim().trim_end_matches('.').to_string();
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            continue;
        }
        out.push(cleaned);
    }
    if out.as_os_str().is_empty() {
        out.push("Datei");
    }
    out
}

/// `name.ext` → `name (1).ext`, falls schon vorhanden.
pub fn unique_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    (1..)
        .map(|i| parent.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .expect("unendlich viele Kandidaten")
}

// ---------------------------------------------------------------------------------------
// Kern

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Zeigt den QR-Code und nimmt Kopplungen an (Desktop).
    Host,
    /// Scannt den QR-Code und verbindet sich (Handy).
    Guest,
}

struct Session {
    peer_id: EndpointId,
    peer: Peer,
    conn: Option<Connection>,
    /// Gast: Adresse des Hosts zum Wiederverbinden.
    host_addr: Option<EndpointAddr>,
    last_activity: Instant,
    generation: u64,
}

struct Transfer {
    view: TransferView,
    hash: Option<Hash>,
    last_emit: Instant,
}

fn is_finished(state: TransferState) -> bool {
    matches!(state, TransferState::Done | TransferState::Failed)
}

pub struct Engine {
    node: Node,
    store: Arc<FsStore>,
    role: Role,
    me: Peer,
    download_dir: Mutex<PathBuf>,
    session: Mutex<Option<Session>>,
    transfers: Mutex<HashMap<u64, Transfer>>,
    next_id: AtomicU64,
    generation: AtomicU64,
    events: broadcast::Sender<Event>,
}

impl Engine {
    pub async fn start(node: Node, data_dir: &Path, role: Role, me: Peer, download_dir: PathBuf) -> Result<Arc<Self>> {
        let blob_dir = data_dir.join("blobs");
        let mut options = StoreOptions::new(&blob_dir);
        options.gc = Some(GcConfig { interval: GC_INTERVAL, add_protected: None });
        let store = FsStore::load_with_opts(blob_dir.join("blobs.db"), options).await.map_err(err)?;
        let (events, _) = broadcast::channel(512);
        let core = Arc::new(Self {
            node,
            store: Arc::new(store),
            role,
            me,
            download_dir: Mutex::new(download_dir),
            session: Mutex::new(None),
            transfers: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            generation: AtomicU64::new(1),
            events,
        });

        // Reste früherer Läufe freigeben (Übertragungen überleben keinen Neustart).
        let _ = core.blobs().tags().delete_prefix("out-").await;
        let _ = core.blobs().tags().delete_prefix("in-").await;

        let blobs = BlobsProtocol::new(core.blobs(), Some(core.blob_access()));
        let ctl = CtlHandler(Arc::downgrade(&core));
        core.node.start_router(|b| b.accept(CTL_ALPN, ctl).accept(iroh_blobs::ALPN, blobs));

        // Logzeilen des Netzwerks weiterreichen.
        let weak = Arc::downgrade(&core);
        let mut log = core.node.subscribe_log();
        tokio::spawn(async move {
            while let Ok(line) = log.recv().await {
                let Some(core) = weak.upgrade() else { break };
                tracing::info!(target: "beamlink_lib", "{line}");
                core.emit(Event::Log { line });
            }
        });
        tokio::spawn(watchdog(Arc::downgrade(&core)));
        Ok(core)
    }

    fn blobs(&self) -> &Store {
        &self.store
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn set_download_dir(&self, dir: PathBuf) {
        *self.download_dir.lock().unwrap() = dir;
    }

    pub fn download_dir(&self) -> PathBuf {
        self.download_dir.lock().unwrap().clone()
    }

    pub fn session_view(&self) -> SessionView {
        let session = self.session.lock().unwrap();
        match session.as_ref() {
            Some(s) => SessionView {
                connected: true,
                peer: Some(s.peer.clone()),
                reconnecting: s.conn.as_ref().is_none_or(|c| c.close_reason().is_some()),
                path: s.conn.as_ref().filter(|c| c.close_reason().is_none()).and_then(net::path_kind),
            },
            None => SessionView::default(),
        }
    }

    pub fn transfers(&self) -> Vec<TransferView> {
        let mut list: Vec<_> = self.transfers.lock().unwrap().values().map(|t| t.view.clone()).collect();
        list.sort_by_key(|t| std::cmp::Reverse(t.id));
        list
    }

    fn emit_session(&self) {
        // Ohne Sitzung zeigt der PC den QR-Code, dann muss sein Relay das Handy hereinlassen.
        self.node.set_waiting_for_pairing(self.peer_id().is_none());
        self.emit(Event::Session { state: self.session_view() });
    }

    fn touch(&self) {
        if let Some(s) = self.session.lock().unwrap().as_mut() {
            s.last_activity = Instant::now();
        }
    }

    fn current_conn(&self) -> Result<Connection> {
        let session = self.session.lock().unwrap();
        let s = session.as_ref().context("Kein Gerät verbunden")?;
        match &s.conn {
            Some(c) if c.close_reason().is_none() => Ok(c.clone()),
            _ => bail!("Verbindung wird wiederhergestellt"),
        }
    }

    /// Wartet kurz, falls die Verbindung gerade neu aufgebaut wird.
    async fn wait_conn(&self, id: u64) -> Result<Connection> {
        let started = Instant::now();
        loop {
            if !self.is_active(id) {
                bail!(CANCELLED);
            }
            match self.current_conn() {
                Ok(conn) => return Ok(conn),
                Err(e) if started.elapsed() > Duration::from_secs(90) || self.peer_id().is_none() => return Err(e),
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }

    fn peer_id(&self) -> Option<EndpointId> {
        self.session.lock().unwrap().as_ref().map(|s| s.peer_id)
    }

    /// Blob-Anfragen nur vom verbundenen Gerät zulassen.
    fn blob_access(self: &Arc<Self>) -> EventSender {
        let mask = EventMask { connected: ConnectMode::Intercept, ..EventMask::DEFAULT };
        let (tx, mut rx) = EventSender::channel(32, mask);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if let ProviderMessage::ClientConnected(msg) = msg {
                    let allowed = weak
                        .upgrade()
                        .and_then(|core| core.peer_id())
                        .is_some_and(|peer| msg.endpoint_id == Some(peer));
                    let res = if allowed { Ok(()) } else { Err(AbortReason::Permission) };
                    msg.tx.send(res).await.ok();
                }
            }
        });
        tx
    }

    // ----- Sitzung ---------------------------------------------------------------------

    /// Gast: mit dem Host aus dem gescannten Ticket koppeln.
    pub async fn pair(self: &Arc<Self>, ticket: &str) -> Result<SessionView> {
        if self.role != Role::Guest {
            bail!("Dieses Gerät zeigt selbst den QR-Code");
        }
        let addr = net::decode_ticket(ticket)?;
        if addr.id == self.node.endpoint().id() {
            bail!("Das ist der eigene Code");
        }
        self.end_session(true).await;
        self.node.remember(addr.clone());
        self.node.adopt_relay(&addr).await?;
        let (conn, peer) = self.dial(&addr).await?;
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        *self.session.lock().unwrap() = Some(Session {
            peer_id: addr.id,
            peer: peer.clone(),
            conn: Some(conn.clone()),
            host_addr: Some(addr),
            last_activity: Instant::now(),
            generation,
        });
        tokio::spawn(serve_connection(Arc::downgrade(self), conn));
        tokio::spawn(guest_keepalive(Arc::downgrade(self), generation));
        self.node.log(format!("Gekoppelt mit {}", peer.name));
        self.emit_session();
        Ok(self.session_view())
    }

    async fn dial(&self, addr: &EndpointAddr) -> Result<(Connection, Peer)> {
        let conn = tokio::time::timeout(Duration::from_secs(25), self.node.endpoint().connect(addr.clone(), CTL_ALPN))
            .await
            .context("Zeitüberschreitung beim Verbinden")?
            .map_err(err)?;
        let hello = Request::Hello { peer: self.me.clone(), addr: self.node.endpoint().addr() };
        match request(&conn, &hello).await? {
            Response::Welcome { peer } => Ok((conn, peer)),
            Response::Error { message } => bail!("Abgelehnt: {message}"),
            Response::Ok => bail!("Unerwartete Antwort"),
        }
    }

    /// Sitzung beenden (Knopf „Trennen“, Inaktivität oder neue Kopplung).
    pub async fn end_session(&self, notify: bool) {
        let old = self.session.lock().unwrap().take();
        let Some(old) = old else { return };
        self.fail_unfinished("Sitzung beendet").await;
        if let Some(conn) = old.conn {
            if notify {
                let _ = tokio::time::timeout(Duration::from_secs(3), request(&conn, &Request::Bye)).await;
            }
            conn.close(0u32.into(), b"bye");
        }
        self.node.log(format!("Sitzung mit {} beendet", old.peer.name));
        self.emit_session();
    }

    /// Host: eingehendes Hello. Neue Kopplung ersetzt die alte; Wiederverbinden desselben
    /// Geräts übernimmt die neue Verbindung.
    async fn accept_hello(&self, conn: &Connection, peer: Peer, addr: EndpointAddr) -> Response {
        if self.role != Role::Host {
            return Response::Error { message: "Dieses Gerät nimmt keine Kopplung an".into() };
        }
        let id = conn.remote_id();
        self.node.remember(addr);
        let replaced = {
            let mut session = self.session.lock().unwrap();
            let replaced = session.as_ref().filter(|s| s.peer_id != id).map(|s| s.peer.name.clone());
            match session.as_mut() {
                Some(s) if s.peer_id == id => {
                    s.conn = Some(conn.clone());
                    s.peer = peer.clone();
                    s.last_activity = Instant::now();
                }
                _ => {
                    let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
                    *session = Some(Session {
                        peer_id: id,
                        peer: peer.clone(),
                        conn: Some(conn.clone()),
                        host_addr: None,
                        last_activity: Instant::now(),
                        generation,
                    });
                }
            }
            replaced
        };
        if let Some(old) = replaced {
            self.fail_unfinished("Sitzung beendet").await;
            self.node.log(format!("{old} wurde durch {} ersetzt", peer.name));
        }
        self.node.log(format!("Gekoppelt mit {}", peer.name));
        self.emit_session();
        Response::Welcome { peer: self.me.clone() }
    }

    async fn handle(self: &Arc<Self>, conn: &Connection, req: Request) -> Response {
        let from_peer = self.peer_id() == Some(conn.remote_id());
        match req {
            Request::Hello { peer, addr } => self.accept_hello(conn, peer, addr).await,
            _ if !from_peer => Response::Error { message: "Nicht gekoppelt".into() },
            Request::Ping => Response::Ok,
            Request::Bye => {
                let me = self.clone();
                tokio::spawn(async move { me.end_session(false).await });
                Response::Ok
            }
            Request::Text { text } => {
                self.touch();
                let from = self.session.lock().unwrap().as_ref().map(|s| s.peer.name.clone()).unwrap_or_default();
                self.emit(Event::Text { from, text });
                Response::Ok
            }
            Request::Offer { hash, label, files, bytes } => {
                self.touch();
                // Wiederholtes Angebot (Antwort ging verloren): nicht doppelt laden.
                if self.unfinished(Some(hash)).iter().any(|(_, d, _)| *d == Direction::Receive) {
                    return Response::Ok;
                }
                let id = self.new_transfer(Direction::Receive, label, files, bytes, TransferState::Waiting, Some(hash));
                tokio::spawn(receive(self.clone(), id, hash, conn.remote_id()));
                Response::Ok
            }
            Request::Progress { hash, done } => {
                self.touch();
                self.update_by_hash(Direction::Send, hash, |v| {
                    v.done = done.min(v.bytes);
                    v.state = TransferState::Running;
                });
                Response::Ok
            }
            Request::Cancel { hash } => {
                for (id, _, _) in self.unfinished(Some(hash)) {
                    self.fail(id, "Von der Gegenstelle abgebrochen");
                }
                self.release(hash).await;
                Response::Ok
            }
            Request::Received { hash } => {
                self.touch();
                let _ = self.blobs().tags().delete(format!("out-{hash}")).await;
                self.update_by_hash(Direction::Send, hash, |v| {
                    v.done = v.bytes;
                    v.state = TransferState::Done;
                });
                Response::Ok
            }
        }
    }

    // ----- Übertragungen ---------------------------------------------------------------

    fn new_transfer(&self, direction: Direction, label: String, files: u32, bytes: u64, state: TransferState, hash: Option<Hash>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let view = TransferView { id, direction, label, files, bytes, done: 0, state, error: None, saved_to: None };
        self.transfers.lock().unwrap().insert(id, Transfer { view: view.clone(), hash, last_emit: Instant::now() });
        self.emit(Event::Transfer { transfer: view });
        id
    }

    /// Ändert eine laufende Übertragung. Fertige und gescheiterte bleiben, wie sie sind.
    fn update(&self, id: u64, f: impl FnOnce(&mut TransferView)) {
        let view = {
            let mut transfers = self.transfers.lock().unwrap();
            let Some(t) = transfers.get_mut(&id) else { return };
            if is_finished(t.view.state) {
                return;
            }
            let before = t.view.state;
            f(&mut t.view);
            // Reine Fortschrittsschritte gedrosselt weiterreichen.
            if t.view.state == before && t.last_emit.elapsed() < EMIT_EVERY {
                return;
            }
            t.last_emit = Instant::now();
            t.view.clone()
        };
        self.emit(Event::Transfer { transfer: view });
    }

    fn fail(&self, id: u64, reason: &str) {
        self.update(id, |v| {
            v.state = TransferState::Failed;
            v.error = Some(reason.to_string());
        });
    }

    /// Noch laufende Übertragungen, wahlweise nur die zu einem Hash.
    fn unfinished(&self, hash: Option<Hash>) -> Vec<(u64, Direction, Option<Hash>)> {
        self.transfers
            .lock()
            .unwrap()
            .values()
            .filter(|t| !is_finished(t.view.state) && (hash.is_none() || t.hash == hash))
            .map(|t| (t.view.id, t.view.direction, t.hash))
            .collect()
    }

    fn is_active(&self, id: u64) -> bool {
        self.transfers.lock().unwrap().get(&id).is_some_and(|t| !is_finished(t.view.state))
    }

    /// Gibt die Daten einer Übertragung im Blob-Speicher frei.
    async fn release(&self, hash: Hash) {
        let _ = self.blobs().tags().delete(format!("out-{hash}")).await;
        let _ = self.blobs().tags().delete(format!("in-{hash}")).await;
    }

    async fn fail_unfinished(&self, reason: &str) {
        for (id, _, hash) in self.unfinished(None) {
            self.fail(id, reason);
            if let Some(hash) = hash {
                self.release(hash).await;
            }
        }
    }

    /// Bricht eine Übertragung ab und sagt der Gegenstelle Bescheid.
    pub async fn cancel(&self, id: u64) {
        let hash = self.transfers.lock().unwrap().get(&id).and_then(|t| t.hash);
        if !self.is_active(id) {
            return;
        }
        self.fail(id, CANCELLED);
        if let Some(hash) = hash {
            self.release(hash).await;
            if let Ok(conn) = self.current_conn() {
                let _ = request(&conn, &Request::Cancel { hash }).await;
            }
        }
    }

    fn update_by_hash(&self, direction: Direction, hash: Hash, f: impl Fn(&mut TransferView)) {
        for (id, d, _) in self.unfinished(Some(hash)) {
            if d == direction {
                self.update(id, &f);
            }
        }
    }

    pub fn clear_finished(&self) {
        self.transfers.lock().unwrap().retain(|_, t| !is_finished(t.view.state));
    }

    /// Dateien/Ordner an das verbundene Gerät schicken.
    pub async fn send(self: &Arc<Self>, sources: Vec<Source>) -> Result<u64> {
        if self.peer_id().is_none() {
            bail!("Kein Gerät verbunden");
        }
        let items = collect_items(&sources)?;
        let files = items.len() as u32;
        let bytes: u64 = items
            .iter()
            .map(|i| match i {
                Item::Path { size, .. } => *size,
                #[cfg(unix)]
                Item::Fd { size, .. } => *size,
            })
            .sum();
        let label = match (&items[..], sources.len()) {
            ([one], _) => item_name(one).rsplit('/').next().unwrap_or_default().to_string(),
            (_, 1) => item_name(&items[0]).split('/').next().unwrap_or_default().to_string(),
            _ => format!("{files} Dateien"),
        };
        let id = self.new_transfer(Direction::Send, label.clone(), files, bytes, TransferState::Preparing, None);
        self.touch();
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(e) = me.prepare_and_offer(id, items, label, files, bytes).await {
                me.fail(id, &format!("{e:#}"));
            }
        });
        Ok(id)
    }

    async fn prepare_and_offer(&self, id: u64, items: Vec<Item>, label: String, files: u32, bytes: u64) -> Result<()> {
        let mut tags: Vec<TempTag> = Vec::with_capacity(items.len());
        let mut entries = Vec::with_capacity(items.len());
        let mut prepared = 0u64;
        for item in items {
            if !self.is_active(id) {
                bail!(CANCELLED);
            }
            let (name, size, tag) = match item {
                Item::Path { path, name, size } => {
                    let progress = self
                        .blobs()
                        .blobs()
                        .add_path_with_opts(AddPathOptions { path, format: BlobFormat::Raw, mode: ImportMode::TryReference });
                    let tag = self.follow_import(id, prepared, progress.stream().await).await?;
                    (name, size, tag)
                }
                #[cfg(unix)]
                Item::Fd { fd, name, size } => {
                    use std::os::fd::FromRawFd;
                    // SAFETY: Kotlin übergibt uns einen eigens abgelösten (detached) Deskriptor.
                    let file = unsafe { std::fs::File::from_raw_fd(fd) };
                    let stream = file_stream(tokio::fs::File::from_std(file));
                    let progress = self.blobs().blobs().add_stream(stream).await;
                    let tag = self.follow_import(id, prepared, progress.stream().await).await?;
                    (name, size, tag)
                }
            };
            prepared += size;
            entries.push((name, tag.hash()));
            tags.push(tag);
            self.touch();
        }
        let collection: Collection = entries.into_iter().collect();
        let root = collection.store(self.blobs()).await.map_err(err)?;
        let hash = root.hash();
        self.blobs().tags().set(format!("out-{hash}"), root.hash_and_format()).await.map_err(err)?;
        drop(tags);
        drop(root);
        {
            let mut transfers = self.transfers.lock().unwrap();
            if let Some(t) = transfers.get_mut(&id) {
                t.hash = Some(hash);
            }
        }
        self.update(id, |v| {
            v.done = 0;
            v.state = TransferState::Waiting;
        });
        let offer = Request::Offer { hash, label, files, bytes };
        let mut attempt = 0;
        loop {
            let conn = self.wait_conn(id).await?;
            match request(&conn, &offer).await {
                Ok(Response::Ok) => return Ok(()),
                Ok(Response::Error { message }) => bail!("{message}"),
                Ok(Response::Welcome { .. }) => bail!("Unerwartete Antwort"),
                Err(e) if attempt >= 3 => return Err(e),
                Err(_) => attempt += 1,
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Verfolgt das Aufnehmen einer Datei (bei großen Dateien dauert die Prüfsumme).
    async fn follow_import(
        &self,
        id: u64,
        before: u64,
        stream: impl n0_future::Stream<Item = AddProgressItem>,
    ) -> Result<TempTag> {
        let mut stream = std::pin::pin!(stream);
        while let Some(item) = stream.next().await {
            match item {
                AddProgressItem::CopyProgress(n) | AddProgressItem::OutboardProgress(n) => {
                    if !self.is_active(id) {
                        bail!(CANCELLED);
                    }
                    self.touch();
                    self.update(id, |v| v.done = (before + n).min(v.bytes));
                }
                AddProgressItem::Done(tag) => return Ok(tag),
                AddProgressItem::Error(e) => return Err(e).context("Datei lässt sich nicht lesen"),
                _ => {}
            }
        }
        bail!("Aufnehmen der Datei abgebrochen")
    }

    pub async fn send_text(&self, text: String) -> Result<()> {
        let conn = self.current_conn()?;
        self.touch();
        match request(&conn, &Request::Text { text }).await? {
            Response::Ok => Ok(()),
            Response::Error { message } => bail!("{message}"),
            Response::Welcome { .. } => bail!("Unerwartete Antwort"),
        }
    }
}

fn item_name(item: &Item) -> &str {
    match item {
        Item::Path { name, .. } => name,
        #[cfg(unix)]
        Item::Fd { name, .. } => name,
    }
}

#[cfg(unix)]
fn file_stream(file: tokio::fs::File) -> impl n0_future::Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    n0_future::stream::unfold(Some(file), |state| async move {
        let mut file = state?;
        let mut buf = vec![0u8; 256 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
}

/// Empfang einer Collection: laden (bei Abbruch oder Hänger neu verbinden und fortsetzen),
/// danach in den Download-Ordner legen und dem Sender Bescheid geben.
async fn receive(core: Arc<Engine>, id: u64, hash: Hash, from: EndpointId) {
    let _ = core.blobs().tags().set(format!("in-{hash}"), HashAndFormat::hash_seq(hash)).await;

    // Der Fortschritt geht nebenher an den Sender, damit er den Download nie aufhält.
    let (report, reports) = watch::channel(0u64);
    tokio::spawn(report_progress(Arc::downgrade(&core), hash, reports));

    let mut pause = Duration::from_secs(1);
    loop {
        if !core.is_active(id) {
            return;
        }
        if core.peer_id() != Some(from) {
            core.fail(id, "Sitzung beendet");
            return;
        }
        match fetch_once(&core, id, hash, from, &report).await {
            Ok(()) => break,
            Err(e) => {
                core.node.log(format!("Übertragung unterbrochen, neuer Versuch: {e:#}"));
                core.update(id, |v| v.state = TransferState::Retrying);
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(5));
            }
        }
    }
    if !core.is_active(id) {
        return;
    }

    match export(&core, hash).await {
        Ok(saved) => {
            core.update(id, |v| {
                v.done = v.bytes;
                v.state = TransferState::Done;
                v.saved_to = Some(saved.display().to_string());
            });
            core.release(hash).await;
            deliver(&core, from, Request::Received { hash }).await;
        }
        Err(e) => {
            core.fail(id, &format!("Speichern fehlgeschlagen: {e:#}"));
            core.release(hash).await;
            deliver(&core, from, Request::Cancel { hash }).await;
        }
    }
}

/// Schickt eine Meldung, bis sie angekommen ist oder die Sitzung endet.
async fn deliver(core: &Engine, to: EndpointId, message: Request) {
    for _ in 0..150 {
        if core.peer_id() != Some(to) {
            return;
        }
        if let Ok(conn) = core.current_conn() {
            if request(&conn, &message).await.is_ok() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn report_progress(core: std::sync::Weak<Engine>, hash: Hash, mut reports: watch::Receiver<u64>) {
    while reports.changed().await.is_ok() {
        let done = *reports.borrow_and_update();
        let Some(core) = core.upgrade() else { return };
        if let Ok(conn) = core.current_conn() {
            let _ = request(&conn, &Request::Progress { hash, done }).await;
        }
        drop(core);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Ein Ladeversuch auf einer eigenen Verbindung; setzt beim bereits Vorhandenen fort.
async fn fetch_once(core: &Engine, id: u64, hash: Hash, from: EndpointId, report: &watch::Sender<u64>) -> Result<()> {
    let content = HashAndFormat::hash_seq(hash);
    let have = core.blobs().remote().local(content).await.map_err(err)?.local_bytes();
    let conn = tokio::time::timeout(STALL_TIMEOUT, core.node.endpoint().connect(from, iroh_blobs::ALPN))
        .await
        .context("Zeitüberschreitung beim Verbinden")?
        .map_err(err)?;
    let mut stream = std::pin::pin!(core.blobs().remote().fetch(conn.clone(), content).stream());
    let mut last_data = Instant::now();
    let result = loop {
        if !core.is_active(id) {
            break Err(anyhow!(CANCELLED));
        }
        match tokio::time::timeout(Duration::from_millis(500), stream.next()).await {
            Err(_) if last_data.elapsed() < STALL_TIMEOUT => {}
            Err(_) => break Err(anyhow!("Seit {} s keine Daten", STALL_TIMEOUT.as_secs())),
            Ok(Some(GetProgressItem::Progress(n))) => {
                last_data = Instant::now();
                core.touch();
                core.update(id, |v| {
                    v.done = (have + n).min(v.bytes);
                    v.state = TransferState::Running;
                });
                report.send_replace(have + n);
            }
            Ok(Some(GetProgressItem::Done(_))) => break Ok(()),
            Ok(Some(GetProgressItem::Error(e))) => break Err(err(e)),
            Ok(None) => break Err(anyhow!("Datenstrom endete vorzeitig")),
        }
    };
    conn.close(0u32.into(), b"done");
    result
}

/// Legt alle Dateien der Collection im Download-Ordner ab; Rückgabe: Datei oder Ordner.
async fn export(core: &Engine, hash: Hash) -> Result<PathBuf> {
    let collection = Collection::load(hash, core.blobs()).await.map_err(err)?;
    let dir = core.download_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("{} lässt sich nicht anlegen", dir.display()))?;
    let entries: Vec<(String, Hash)> = collection.iter().cloned().collect();
    // Ordner-Wurzel umbenennen, wenn es sie schon gibt („Fotos“ → „Fotos (1)“).
    let mut root_map: HashMap<String, PathBuf> = HashMap::new();
    let mut tops: Vec<PathBuf> = Vec::new();
    for (name, blob) in entries {
        let rel = safe_relative_path(&name);
        let mut comps = rel.components();
        let head = comps.next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
        let rest: PathBuf = comps.collect();
        let target = if rest.as_os_str().is_empty() {
            let target = unique_path(dir.join(&head));
            tops.push(target.clone());
            target
        } else {
            let root = root_map
                .entry(head.clone())
                .or_insert_with(|| {
                    let root = unique_path(dir.join(&head));
                    tops.push(root.clone());
                    root
                })
                .clone();
            unique_path(root.join(rest))
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        core.blobs()
            .blobs()
            .export_with_opts(ExportOptions { hash: blob, target: target.clone(), mode: ExportMode::TryReference })
            .await
            .map_err(err)?;
    }
    // Eine Datei oder ein Ordner: genau dorthin zeigen, sonst auf den Download-Ordner.
    Ok(match &tops[..] {
        [one] => one.clone(),
        _ => dir,
    })
}

/// Bearbeitet die Anfragen der Gegenstelle auf einer Verbindung.
async fn serve_connection(core: std::sync::Weak<Engine>, conn: Connection) {
    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
        let Some(core) = core.upgrade() else { break };
        let conn = conn.clone();
        tokio::spawn(async move {
            let req = match read_frame::<Request>(&mut recv).await {
                Ok(r) => r,
                Err(_) => return,
            };
            let resp = core.handle(&conn, req).await;
            let _ = write_frame(&mut send, &resp).await;
            let _ = send.finish();
        });
    }
    if let Some(core) = core.upgrade() {
        core.emit_session();
    }
}

#[derive(Clone)]
struct CtlHandler(std::sync::Weak<Engine>);

impl std::fmt::Debug for CtlHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CtlHandler")
    }
}

impl ProtocolHandler for CtlHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        serve_connection(self.0.clone(), conn).await;
        Ok(())
    }
}

/// Gast: hält die Verbindung am Leben und verbindet sich nach Abbrüchen sofort neu.
async fn guest_keepalive(core: std::sync::Weak<Engine>, generation: u64) {
    loop {
        let Some(core) = core.upgrade() else { return };
        let (conn, addr) = {
            let session = core.session.lock().unwrap();
            match session.as_ref() {
                Some(s) if s.generation == generation => (s.conn.clone(), s.host_addr.clone()),
                _ => return,
            }
        };
        if let Some(conn) = conn.filter(|c| c.close_reason().is_none()) {
            tokio::select! {
                _ = conn.closed() => {}
                _ = tokio::time::sleep(KEEPALIVE) => {
                    if request(&conn, &Request::Ping).await.is_err() {
                        conn.close(0u32.into(), b"stale");
                    }
                }
            }
            continue;
        }
        core.emit_session();
        let Some(addr) = addr else { return };
        let Ok((conn, peer)) = core.dial(&addr).await else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let still_same = {
            let mut session = core.session.lock().unwrap();
            match session.as_mut() {
                Some(s) if s.generation == generation => {
                    s.conn = Some(conn.clone());
                    s.peer = peer;
                    true
                }
                _ => false,
            }
        };
        if !still_same {
            conn.close(0u32.into(), b"stale");
            return;
        }
        tokio::spawn(serve_connection(Arc::downgrade(&core), conn));
        core.node.log("Verbindung wiederhergestellt");
        core.emit_session();
    }
}

/// Beendet Sitzungen nach Inaktivität. Laufende Übertragungen melden laufend Aktivität;
/// eine, die 5 Minuten lang gar nicht vorankommt, hält die Sitzung nicht mehr offen.
async fn watchdog(core: std::sync::Weak<Engine>) {
    let mut path = None;
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let Some(core) = core.upgrade() else { return };
        // Der Weg kann sich im Lauf der Sitzung ändern (Relay → direkt und zurück).
        let now = core.session_view().path;
        if now != path {
            path = now;
            core.emit_session();
        }
        let idle = core
            .session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.last_activity.elapsed() > IDLE_TIMEOUT);
        if idle {
            core.node.log("Sitzung nach 5 Minuten ohne Aktivität beendet");
            core.end_session(true).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_sanitized() {
        assert_eq!(safe_relative_path("../../etc/passwd"), PathBuf::from("etc").join("passwd"));
        assert_eq!(safe_relative_path("Fotos/Urlaub/a.jpg"), PathBuf::from("Fotos").join("Urlaub").join("a.jpg"));
        assert_eq!(safe_relative_path("C:\\x\\y.txt"), PathBuf::from("C_").join("x").join("y.txt"));
        assert_eq!(safe_relative_path("a<b>.txt"), PathBuf::from("a_b_.txt"));
        assert_eq!(safe_relative_path(""), PathBuf::from("Datei"));
    }

    #[test]
    fn unique_paths_do_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("beamlink-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(unique_path(a.clone()), dir.join("a (1).txt"));
        std::fs::write(dir.join("a (1).txt"), b"x").unwrap();
        assert_eq!(unique_path(a), dir.join("a (2).txt"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
