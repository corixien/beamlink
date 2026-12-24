//! Übertragung über eine langsame, störanfällige Leitung, komplett lokal: eigenes Relay,
//! davor ein Proxy, der die Bandbreite drosselt, Verbindungen kappen und die Leitung
//! einfrieren kann. So lassen sich Hänger nachstellen, ohne das Internet zu belasten.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use beamlink_lib::{
    engine::{Direction, Engine, Event, Peer, Role, Source, TransferState, TransferView},
    net::Node,
};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};

/// Einfache Laufzeit je Richtung.
const DELAY: Duration = Duration::from_millis(50);
/// Bandbreite je Richtung, ähnlich einem langsamen Anschluss.
const MBIT: f64 = 3.0;

#[derive(Default)]
struct Link {
    /// Einfrieren: Sockets bleiben offen, es fließt nichts mehr.
    frozen: AtomicBool,
    /// Jede Erhöhung kappt alle bestehenden Verbindungen.
    cut: AtomicU64,
}

/// Gemeinsame Bandbreite je Richtung.
struct Bucket {
    bytes_per_sec: f64,
    next: Mutex<Instant>,
}

impl Bucket {
    async fn take(&self, n: usize) {
        let until = {
            let mut next = self.next.lock().await;
            // Etwas Guthaben zulassen: Windows-Timer schlafen bis zu 16 ms zu lang.
            let now = Instant::now();
            let start = (*next).max(now.checked_sub(Duration::from_millis(50)).unwrap_or(now));
            *next = start + Duration::from_secs_f64(n as f64 / self.bytes_per_sec);
            *next
        };
        tokio::time::sleep_until(until.into()).await;
    }
}

/// Eine Richtung: liest sofort weg (große Warteschlange wie in Modem und Tunnel), liefert
/// dann gedrosselt und verzögert aus.
async fn pump(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    bucket: Arc<Bucket>,
    link: Arc<Link>,
    generation: u64,
) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<(Instant, Vec<u8>)>(2048);
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            let n = match from.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            if tx.send((Instant::now() + DELAY, buf[..n].to_vec())).await.is_err() {
                return;
            }
        }
    });
    loop {
        if link.cut.load(Ordering::SeqCst) != generation {
            break;
        }
        let (due, chunk) = match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Some(item)) => item,
            Ok(None) => break,
            Err(_) => continue,
        };
        while link.frozen.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bucket.take(chunk.len()).await;
        tokio::time::sleep_until(due.into()).await;
        if link.cut.load(Ordering::SeqCst) != generation || to.write_all(&chunk).await.is_err() {
            break;
        }
    }
    reader.abort();
}

async fn proxy(listener: TcpListener, target: SocketAddr, mbit: f64, link: Arc<Link>) {
    let bucket = |mbit: f64| Arc::new(Bucket { bytes_per_sec: mbit * 1e6 / 8.0, next: Mutex::new(Instant::now()) });
    let (up, down) = (bucket(mbit), bucket(mbit));
    while let Ok((client, _)) = listener.accept().await {
        let Ok(server) = TcpStream::connect(target).await else { continue };
        let generation = link.cut.load(Ordering::SeqCst);
        let (cr, cw) = client.into_split();
        let (sr, sw) = server.into_split();
        tokio::spawn(pump(cr, sw, up.clone(), link.clone(), generation));
        tokio::spawn(pump(sr, cw, down.clone(), link.clone(), generation));
    }
}

async fn wait_for(engine: &Engine, direction: Direction, label: &str, secs: u64, mut ok: impl FnMut(&TransferView) -> bool) -> TransferView {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Some(t) = engine.transfers().into_iter().find(|t| t.direction == direction && t.label == label && ok(t)) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{label}: Zeit abgelaufen, Stand {:?}", engine.transfers());
}

/// Schickt einen Text und misst, wie lange er braucht (inklusive Antwort).
async fn text_latency(from: &Engine, text: &str) -> Duration {
    let t0 = Instant::now();
    from.send_text(text.into()).await.expect("Text kommt durch");
    t0.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_link_cut_and_freeze() {
    let mut relay = ServerConfig::default();
    relay.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let server = Server::spawn(relay).await.unwrap();
    let target = server.http_addr().unwrap();

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let link = Arc::new(Link::default());
    tokio::spawn(proxy(listener, target, MBIT, link.clone()));
    // SAFETY: Der Test ist der einzige in diesem Prozess.
    unsafe {
        std::env::set_var("BEAMLINK_RELAY_URL", format!("http://127.0.0.1:{port}/"));
        std::env::set_var("BEAMLINK_RELAY_ONLY", "1");
    }

    let root = std::env::temp_dir().join(format!("beamlink-slow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let data: Vec<u8> = (0..4_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    for name in ["a.bin", "b.bin", "c.bin"] {
        let mut content = data.clone();
        content[..name.len()].copy_from_slice(name.as_bytes());
        std::fs::write(root.join(name), content).unwrap();
    }

    let peer = |name: &str| Peer { name: name.into(), platform: "test".into() };
    let host = Engine::start(Node::spawn(iroh::SecretKey::generate()).await.unwrap(), &root.join("h"), Role::Host, peer("PC"), root.join("h-dl"))
        .await
        .unwrap();
    let guest = Engine::start(Node::spawn(iroh::SecretKey::generate()).await.unwrap(), &root.join("g"), Role::Guest, peer("Handy"), root.join("g-dl"))
        .await
        .unwrap();
    let mut host_events = host.subscribe();
    tokio::spawn(async move {
        while let Ok(e) = host_events.recv().await {
            if let Event::Log { line } = e {
                println!("host: {line}");
            }
        }
    });
    let mut guest_events = guest.subscribe();
    let started = Instant::now();
    tokio::spawn(async move {
        while let Ok(e) = guest_events.recv().await {
            match e {
                Event::Log { line } => println!("{:6.1} guest: {line}", started.elapsed().as_secs_f64()),
                Event::Transfer { transfer: t } if t.done % 8 == 0 || t.state != TransferState::Running => {
                    println!("{:6.1} guest: {} {} {:?}", started.elapsed().as_secs_f64(), t.label, t.done, t.state)
                }
                _ => {}
            }
        }
    });
    guest.pair(&host.node().info().ticket).await.unwrap();

    // 1) 4 MB über 3 Mbit/s (ideal ca. 11 s). Währenddessen muss Text zügig durchkommen.
    let t0 = Instant::now();
    host.send(vec![Source::Path(root.join("a.bin"))]).await.unwrap();
    wait_for(&guest, Direction::Receive, "a.bin", 30, |t| t.done > 500_000).await;
    let latency = text_latency(&guest, "während").await;
    wait_for(&guest, Direction::Receive, "a.bin", 120, |t| t.state == TransferState::Done).await;
    let took = t0.elapsed();
    println!("MESSUNG sauber: {:.1} s, Text während der Übertragung {:.0} ms", took.as_secs_f64(), latency.as_secs_f64() * 1000.0);
    wait_for(&host, Direction::Send, "a.bin", 20, |t| t.state == TransferState::Done).await;
    assert!(took < Duration::from_secs(30), "zu langsam: {took:?}");
    assert!(latency < Duration::from_secs(3), "Steuerkanal verstopft: {latency:?}");

    // 2) Alle Verbindungen mittendrin kappen: muss fortsetzen.
    let t0 = Instant::now();
    host.send(vec![Source::Path(root.join("b.bin"))]).await.unwrap();
    wait_for(&guest, Direction::Receive, "b.bin", 30, |t| t.done > 1_000_000).await;
    link.cut.fetch_add(1, Ordering::SeqCst);
    wait_for(&guest, Direction::Receive, "b.bin", 90, |t| t.state == TransferState::Done).await;
    println!("MESSUNG nach Kappen: {:.1} s", t0.elapsed().as_secs_f64());
    wait_for(&host, Direction::Send, "b.bin", 60, |t| t.state == TransferState::Done).await;

    // 3) Leitung 20 s einfrieren (Funkloch): muss danach von selbst weiterlaufen.
    let t0 = Instant::now();
    guest.send(vec![Source::Path(root.join("c.bin"))]).await.unwrap();
    wait_for(&host, Direction::Receive, "c.bin", 30, |t| t.done > 1_000_000).await;
    link.frozen.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(20)).await;
    link.frozen.store(false, Ordering::SeqCst);
    wait_for(&host, Direction::Receive, "c.bin", 90, |t| t.state == TransferState::Done).await;
    println!("MESSUNG nach Funkloch (20 s): {:.1} s", t0.elapsed().as_secs_f64());
    wait_for(&guest, Direction::Send, "c.bin", 60, |t| t.state == TransferState::Done).await;

    // 4) Abbrechen beim Empfänger: beide Seiten sehen es, nichts bleibt „laufend“.
    std::fs::write(root.join("d.bin"), &data[..3_000_000]).unwrap();
    host.send(vec![Source::Path(root.join("d.bin"))]).await.unwrap();
    let t = wait_for(&guest, Direction::Receive, "d.bin", 30, |t| t.done > 500_000).await;
    guest.cancel(t.id).await;
    wait_for(&host, Direction::Send, "d.bin", 30, |t| t.state == TransferState::Failed).await;
    assert!(!root.join("g-dl/d.bin").exists(), "Abgebrochenes wird nicht gespeichert");

    // 5) Trennen mitten in der Übertragung: beide Seiten beenden sie.
    std::fs::write(root.join("e.bin"), &data[..3_100_000]).unwrap();
    host.send(vec![Source::Path(root.join("e.bin"))]).await.unwrap();
    wait_for(&guest, Direction::Receive, "e.bin", 30, |t| t.done > 500_000).await;
    guest.end_session(true).await;
    wait_for(&host, Direction::Send, "e.bin", 30, |t| t.state == TransferState::Failed).await;
    wait_for(&guest, Direction::Receive, "e.bin", 30, |t| t.state == TransferState::Failed).await;

    for (dir, name) in [("g-dl", "a.bin"), ("g-dl", "b.bin"), ("h-dl", "c.bin")] {
        assert_eq!(std::fs::read(root.join(dir).join(name)).unwrap(), std::fs::read(root.join(name)).unwrap());
    }
    host.node().shutdown().await;
    guest.node().shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
