//! Eingebettetes Relay der Desktop-App (Meilenstein 3).
//!
//! Der PC betreibt ein eigenes `iroh-relay` und macht es über einen Cloudflare-Quick-Tunnel
//! (ohne Konto) als `https://<zufall>.trycloudflare.com:8443/` erreichbar. Diese URL steht
//! im Ticket; das Handy übernimmt sie als Relay. Damit der PC seine eigenen Relay-Daten nicht
//! über die Internetleitung schickt (PC → Cloudflare → PC), löst er den Tunnel-Namen selbst
//! auf `127.0.0.1` auf und vertraut dem selbst erzeugten Zertifikat des lokalen Relays.
//!
//! Zugang: der PC selbst plus jedes Gerät, das sich verbindet, während der PC auf eine
//! Kopplung wartet (also seinen QR-Code zeigt). Während einer Sitzung nur noch diese Geräte.

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use iroh::{
    EndpointId, RelayUrl,
    dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData},
    tls::CaTlsConfig,
};
use iroh_relay::server::{
    Access, AccessControl, CertConfig, ClientRequest, RelayConfig, RelayUrls, Server,
    ServerConfig, TlsConfig,
};
use n0_future::boxed::BoxFuture;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

/// Öffentlicher Port am Cloudflare-Rand. 8443 ist einer der HTTPS-Ports, die Cloudflare
/// durchreicht; lokal lauscht das Relay auf demselben Port, damit die URL für PC und Handy
/// gleich ist.
const PUBLIC_PORT: u16 = 8443;
const TUNNEL_START_TIMEOUT: Duration = Duration::from_secs(45);
const DNS_READY_TIMEOUT: Duration = Duration::from_secs(120);

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{e:#}")
}

/// Sucht `cloudflared`: `BEAMLINK_CLOUDFLARED`, dann neben der App (mitgeliefert),
/// dann `PATH`, dann der Ort, an den `winget install Cloudflare.cloudflared` installiert.
pub fn find_cloudflared() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BEAMLINK_CLOUDFLARED") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" };
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if cfg!(windows) {
        for base in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(base) {
                let candidate = PathBuf::from(dir).join("cloudflared").join(exe);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Zugangskontrolle: eigenes Gerät immer, andere nur gekoppelt oder im Kopplungsfenster.
#[derive(Debug)]
pub struct PairingAccess {
    own: EndpointId,
    allowed: Mutex<HashSet<EndpointId>>,
    /// Wartet der PC gerade auf eine Kopplung?
    waiting: AtomicBool,
}

impl PairingAccess {
    fn new(own: EndpointId) -> Self {
        Self {
            own,
            allowed: Mutex::new(HashSet::new()),
            waiting: AtomicBool::new(true),
        }
    }

    /// Offen, solange der QR-Code gezeigt wird; zu, während eine Sitzung läuft.
    pub fn set_waiting(&self, waiting: bool) {
        self.waiting.store(waiting, Ordering::SeqCst);
    }

    fn decide(&self, id: EndpointId) -> Access {
        if id == self.own {
            return Access::Allow;
        }
        let mut allowed = self.allowed.lock().unwrap();
        if allowed.contains(&id) {
            return Access::Allow;
        }
        if self.waiting.load(Ordering::SeqCst) {
            allowed.insert(id);
            return Access::Allow;
        }
        Access::Deny {
            reason: Some("Gerät ist nicht gekoppelt".into()),
        }
    }
}

impl AccessControl for PairingAccess {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        self.decide(request.endpoint_id())
    }
}

/// Löst den Tunnel-Namen lokal auf 127.0.0.1 auf, alles andere normal.
#[derive(Debug, Clone)]
struct LocalOverride {
    host: String,
    inner: DnsResolver,
}

impl LocalOverride {
    fn matches(&self, host: &str) -> bool {
        host.trim_end_matches('.').eq_ignore_ascii_case(&self.host)
    }
}

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

impl Resolver for LocalOverride {
    fn lookup_ipv4(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv4Addr>, DnsError>> {
        if self.matches(&host) {
            return Box::pin(async { Ok(Box::new(std::iter::once(Ipv4Addr::LOCALHOST)) as BoxIter<_>) });
        }
        let inner = self.inner.clone();
        Box::pin(async move {
            let addrs: Vec<Ipv4Addr> = inner
                .lookup_ipv4(host, LOOKUP_TIMEOUT)
                .await?
                .filter_map(|ip| match ip {
                    IpAddr::V4(a) => Some(a),
                    IpAddr::V6(_) => None,
                })
                .collect();
            Ok(Box::new(addrs.into_iter()) as BoxIter<_>)
        })
    }

    fn lookup_ipv6(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv6Addr>, DnsError>> {
        if self.matches(&host) {
            // Das lokale Relay lauscht nur auf IPv4.
            return Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<_>) });
        }
        let inner = self.inner.clone();
        Box::pin(async move {
            let addrs: Vec<Ipv6Addr> = inner
                .lookup_ipv6(host, LOOKUP_TIMEOUT)
                .await?
                .filter_map(|ip| match ip {
                    IpAddr::V6(a) => Some(a),
                    IpAddr::V4(_) => None,
                })
                .collect();
            Ok(Box::new(addrs.into_iter()) as BoxIter<_>)
        })
    }

    fn lookup_txt(&self, host: String) -> BoxFuture<Result<BoxIter<TxtRecordData>, DnsError>> {
        let inner = self.inner.clone();
        Box::pin(async move {
            let records: Vec<TxtRecordData> = inner.lookup_txt(host, LOOKUP_TIMEOUT).await?.collect();
            Ok(Box::new(records.into_iter()) as BoxIter<_>)
        })
    }

    fn clear_cache(&self) {
        self.inner.clear_cache();
    }

    fn reset(&self) -> Box<dyn Resolver> {
        self.inner.reset();
        Box::new(self.clone())
    }
}

/// Das laufende eingebettete Relay samt Tunnel.
pub struct RelayHost {
    pub url: RelayUrl,
    host: String,
    cert: CertificateDer<'static>,
    /// `true`, wenn das Relay lokal auf dem öffentlichen Port lauscht und der PC es
    /// direkt erreicht; sonst geht der PC selbst auch über den Tunnel.
    local: bool,
    pub access: Arc<PairingAccess>,
    _server: Server,
    _tunnel: Child,
}

impl std::fmt::Debug for RelayHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayHost")
            .field("url", &self.url)
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl RelayHost {
    pub async fn start(cloudflared: &Path, own: EndpointId) -> Result<Self> {
        // Lokal möglichst auf dem öffentlichen Port, sonst irgendein Port (dann ohne Abkürzung).
        let (https_listener, local) = match std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, PUBLIC_PORT)) {
            Ok(l) => (l, true),
            Err(_) => (std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?, false),
        };
        let port = https_listener.local_addr()?.port();

        let mut cmd = Command::new(cloudflared);
        cmd.args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("https://127.0.0.1:{port}"),
            "--no-tls-verify",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: kein Konsolenfenster
        let mut tunnel = cmd.spawn().context("cloudflared lässt sich nicht starten")?;

        let stderr = tunnel.stderr.take().context("keine Ausgabe von cloudflared")?;
        let mut lines = BufReader::new(stderr).lines();
        let host = tokio::time::timeout(TUNNEL_START_TIMEOUT, async {
            while let Some(line) = lines.next_line().await? {
                if let Some(host) = find_tunnel_host(&line) {
                    return Ok(host);
                }
            }
            bail!("cloudflared hat sich ohne Tunnel-Adresse beendet")
        })
        .await
        .context("cloudflared liefert keine Tunnel-Adresse")??;
        // Weiter mitlesen, damit die Pipe nicht vollläuft.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

        let url: RelayUrl = format!("https://{host}:{PUBLIC_PORT}/").parse().map_err(err)?;

        let certified = rcgen::generate_simple_self_signed(vec![host.clone()]).map_err(err)?;
        let cert = certified.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der()));
        let server_config = rustls::ServerConfig::builder_with_provider(iroh::tls::default_provider())
            .with_safe_default_protocol_versions()
            .map_err(err)?
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key)
            .map_err(err)?;

        let access = Arc::new(PairingAccess::new(own));
        let http_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut relay = RelayConfig::from_http_listener(http_listener)?;
        relay.tls = Some(TlsConfig::from_https_listener(
            https_listener,
            CertConfig::Manual { server_config },
        )?);
        relay.access = access.clone();
        relay.relay_urls = Some(RelayUrls::new([url.clone()]).map_err(err)?);
        let mut config = ServerConfig::default();
        config.relay = Some(relay);
        let server = Server::spawn(config).await.map_err(err)?;

        // Erst weitermachen, wenn der Tunnel-Name öffentlich auflösbar ist; sonst merkt sich
        // das Handy womöglich eine negative DNS-Antwort.
        let deadline = Instant::now() + DNS_READY_TIMEOUT;
        while Instant::now() < deadline {
            if tokio::net::lookup_host((host.as_str(), 443)).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }

        Ok(Self {
            url,
            host,
            cert,
            local,
            access,
            _server: server,
            _tunnel: tunnel,
        })
    }

    /// DNS-Resolver für den eigenen Endpoint (nur wenn das Relay lokal erreichbar ist).
    pub fn dns_resolver(&self) -> Option<DnsResolver> {
        self.local.then(|| {
            DnsResolver::custom(LocalOverride {
                host: self.host.clone(),
                inner: DnsResolver::new(),
            })
        })
    }

    /// TLS-Vertrauen für den eigenen Endpoint: normale Wurzeln plus eigenes Zertifikat.
    pub fn ca_tls_config(&self) -> CaTlsConfig {
        CaTlsConfig::embedded().with_extra_roots([self.cert.clone()])
    }

    pub fn is_local(&self) -> bool {
        self.local
    }
}

fn find_tunnel_host(line: &str) -> Option<String> {
    let start = line.find("https://")? + "https://".len();
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        .unwrap_or(rest.len());
    let host = &rest[..end];
    (host.ends_with(".trycloudflare.com") && host != "api.trycloudflare.com").then(|| host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tunnel_host_in_cloudflared_output() {
        let line = "2026-12-19T13:51:53Z INF |  https://kinda-unlock-gives-would.trycloudflare.com                                 |";
        assert_eq!(
            find_tunnel_host(line).as_deref(),
            Some("kinda-unlock-gives-would.trycloudflare.com")
        );
        assert_eq!(find_tunnel_host("Requesting new quick Tunnel on trycloudflare.com..."), None);
        assert_eq!(find_tunnel_host("https://api.trycloudflare.com/tunnel"), None);
    }

    #[test]
    fn admits_while_waiting_then_only_known_devices() {
        let own = iroh::SecretKey::generate().public();
        let phone = iroh::SecretKey::generate().public();
        let stranger = iroh::SecretKey::generate().public();
        let access = PairingAccess::new(own);
        assert_eq!(access.decide(own), Access::Allow);
        // Wartet auf Kopplung, egal wie lange schon: das Handy darf rein.
        assert_eq!(access.decide(phone), Access::Allow);
        // Sitzung läuft: bekannte Geräte bleiben, Fremde nicht.
        access.set_waiting(false);
        assert_eq!(access.decide(phone), Access::Allow);
        assert!(matches!(access.decide(stranger), Access::Deny { .. }));
        // Nach Sitzungsende zeigt der PC wieder den Code.
        access.set_waiting(true);
        assert_eq!(access.decide(stranger), Access::Allow);
    }
}
