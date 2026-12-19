//! Ende-zu-Ende-Test: zwei BeamLink-Instanzen koppeln sich und tauschen Dateien,
//! einen Ordner und Text aus. Nutzt die öffentlichen n0-Relays nur zum Verbindungsaufbau;
//! die Daten laufen lokal direkt.

use std::{path::Path, time::Duration};

use beamlink_lib::{
    engine::{Direction, Engine, Event, Peer, Role, Source, TransferState},
    net::Node,
};

fn peer(name: &str) -> Peer {
    Peer { name: name.into(), platform: "test".into() }
}

async fn wait_transfer(engine: &Engine, direction: Direction, label: &str) -> beamlink_lib::engine::TransferView {
    for _ in 0..600 {
        if let Some(t) = engine
            .transfers()
            .into_iter()
            .find(|t| t.direction == direction && t.label == label && matches!(t.state, TransferState::Done | TransferState::Failed))
        {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Übertragung {label} nicht fertig: {:?}", engine.transfers());
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pair_send_files_folder_and_text() {
    let root = std::env::temp_dir().join(format!("beamlink-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (host_data, host_dl) = (root.join("host-data"), root.join("host-dl"));
    let (guest_data, guest_dl) = (root.join("guest-data"), root.join("guest-dl"));
    let src = root.join("src");
    std::fs::create_dir_all(src.join("Ordner/Unter")).unwrap();
    let big = pattern(3_000_000, 7);
    std::fs::write(src.join("gross.bin"), &big).unwrap();
    std::fs::write(src.join("Ordner/a.txt"), b"Hallo").unwrap();
    std::fs::write(src.join("Ordner/Unter/b.txt"), b"Welt").unwrap();

    let host_node = Node::spawn(iroh::SecretKey::generate()).await.unwrap();
    let guest_node = Node::spawn(iroh::SecretKey::generate()).await.unwrap();
    let host = Engine::start(host_node, &host_data, Role::Host, peer("PC"), host_dl.clone()).await.unwrap();
    let guest = Engine::start(guest_node, &guest_data, Role::Guest, peer("Handy"), guest_dl.clone()).await.unwrap();
    let mut host_events = host.subscribe();

    let ticket = host.node().info().ticket;
    let view = guest.pair(&ticket).await.unwrap();
    assert!(view.connected);
    assert_eq!(view.peer.unwrap().name, "PC");
    assert!(host.session_view().connected, "Host kennt die Sitzung");

    // Handy -> PC: Datei und Ordner
    guest
        .send(vec![Source::Path(src.join("gross.bin")), Source::Path(src.join("Ordner"))])
        .await
        .unwrap();
    let t = wait_transfer(&host, Direction::Receive, "3 Dateien").await;
    assert!(t.state == TransferState::Done, "{t:?}");
    assert_eq!(t.saved_to.as_deref(), Some(host_dl.to_str().unwrap()));
    assert_eq!(std::fs::read(host_dl.join("gross.bin")).unwrap(), big);
    assert_eq!(std::fs::read(host_dl.join("Ordner/a.txt")).unwrap(), b"Hallo");
    assert_eq!(std::fs::read(host_dl.join("Ordner/Unter/b.txt")).unwrap(), b"Welt");
    let sent = wait_transfer(&guest, Direction::Send, "3 Dateien").await;
    assert_eq!(sent.state, TransferState::Done, "Sender erfährt den Abschluss: {sent:?}");
    // Originale bleiben erhalten (Import ohne Kopie darf nichts verschieben).
    assert_eq!(std::fs::read(src.join("gross.bin")).unwrap(), big);

    // Gleicher Name nochmal: kein Überschreiben
    guest.send(vec![Source::Path(src.join("Ordner/a.txt"))]).await.unwrap();
    let t = wait_transfer(&host, Direction::Receive, "a.txt").await;
    assert_eq!(t.state, TransferState::Done);
    assert!(host_dl.join("a.txt").exists());

    // PC -> Handy
    host.send(vec![Source::Path(src.join("Ordner/Unter/b.txt"))]).await.unwrap();
    let t = wait_transfer(&guest, Direction::Receive, "b.txt").await;
    assert_eq!(t.state, TransferState::Done, "{t:?}");
    assert_eq!(std::fs::read(guest_dl.join("b.txt")).unwrap(), b"Welt");

    // Text
    guest.send_text("Zwischenablage ✓".into()).await.unwrap();
    let text = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Event::Text { text, .. }) = host_events.recv().await {
                return text;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(text, "Zwischenablage ✓");

    // Trennen
    guest.end_session(true).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!host.session_view().connected, "Host hat Trennung bemerkt");

    host.node().shutdown().await;
    guest.node().shutdown().await;
    let _ = std::fs::remove_dir_all(Path::new(&root));
}
