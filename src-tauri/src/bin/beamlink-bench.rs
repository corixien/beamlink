//! Kommandozeilen-Gegenstelle für Durchsatztests (Meilenstein 2).
//!
//! beamlink-bench listen [--tunnel] Ticket ausgeben und auf Tests warten
//!                                  (--tunnel: eigenes Relay über cloudflared)
//! beamlink-bench run <TICKET> [MB] Test gegen eine Gegenstelle laufen lassen
//! beamlink-bench decode <TICKET>   Adressen in einem Ticket anzeigen
//! beamlink-bench host <ORDNER> [--tunnel]  PC-Seite ohne Fenster (Tests)

use anyhow::{Result, bail};
use beamlink_lib::{engine, net};

#[tokio::main]
async fn main() -> Result<()> {
    // Logs von iroh z. B. mit RUST_LOG=iroh=debug einschalten.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("listen") => {
            let key = iroh::SecretKey::generate();
            let node = if args.iter().any(|a| a == "--tunnel") {
                let Some(cloudflared) = beamlink_lib::relay_host::find_cloudflared() else {
                    bail!("cloudflared nicht gefunden (BEAMLINK_CLOUDFLARED setzen)");
                };
                net::Node::spawn_hosting(key, &cloudflared).await?
            } else {
                net::Node::spawn(key).await?
            };
            node.start_router(|b| b);
            let info = node.info();
            println!("endpoint: {}", info.endpoint_id);
            println!("relay:    {}", info.relay_url.as_deref().unwrap_or("-"));
            println!("direct:   {}", info.direct_addrs.join(", "));
            println!("eigenes Relay: {}", if info.hosts_relay { "ja" } else { "nein" });
            println!("TICKET {}", info.ticket);
            let mut log = node.subscribe_log();
            loop {
                tokio::select! {
                    line = log.recv() => match line {
                        Ok(line) => println!("{line}"),
                        Err(_) => break,
                    },
                    _ = tokio::signal::ctrl_c() => break,
                }
            }
            node.shutdown().await;
        }
        Some("run") => {
            let Some(ticket) = args.get(1) else {
                bail!("Ticket fehlt");
            };
            let mb: u64 = args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(50);
            let node = net::Node::spawn(iroh::SecretKey::generate()).await?;
            let report = node.bench(ticket, mb * 1_000_000).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            node.shutdown().await;
        }
        Some("host") => {
            // Vollständige PC-Seite ohne Fenster: host <download-ordner> [--tunnel]
            let dir = args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "beamlink-empfang".into());
            let key = iroh::SecretKey::generate();
            let node = if args.iter().any(|a| a == "--tunnel") {
                let Some(cloudflared) = beamlink_lib::relay_host::find_cloudflared() else {
                    bail!("cloudflared nicht gefunden (BEAMLINK_CLOUDFLARED setzen)");
                };
                net::Node::spawn_hosting(key, &cloudflared).await?
            } else {
                net::Node::spawn(key).await?
            };
            let data = std::env::temp_dir().join(format!("beamlink-host-{}", std::process::id()));
            let me = engine::Peer { name: "BeamLink-CLI".into(), platform: "windows".into() };
            let dir = std::path::absolute(dir)?;
            let engine = engine::Engine::start(node, &data, engine::Role::Host, me, dir).await?;
            let mut events = engine.subscribe();
            println!("TICKET {}", engine.node().info().ticket);
            // Eingaben zum Testen: `send <pfad>` oder `text <inhalt>`.
            let mut input = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(tokio::io::stdin()));
            loop {
                tokio::select! {
                    Ok(Some(line)) = input.next_line() => {
                        let result = match line.trim().split_once(' ') {
                            Some(("send", path)) => engine.send(vec![engine::Source::Path(path.into())]).await.map(drop),
                            Some(("text", text)) => engine.send_text(text.into()).await,
                            _ => Err(anyhow::anyhow!("send <pfad> oder text <inhalt>")),
                        };
                        if let Err(e) = result {
                            println!("FEHLER {e:#}");
                        }
                    }
                    ev = events.recv() => match ev {
                        Ok(engine::Event::Session { state }) => {
                            println!("SESSION {}", serde_json::to_string(&state)?);
                            if !state.connected {
                                println!("TICKET {}", engine.node().info().ticket);
                            }
                        }
                        Ok(engine::Event::Transfer { transfer }) => println!(
                            "TRANSFER {} {}/{} {:?} {}",
                            transfer.label, transfer.done, transfer.bytes, transfer.state,
                            engine.session_view().path.unwrap_or_default()
                        ),
                        Ok(engine::Event::Text { from, text }) => println!("TEXT {from}: {text}"),
                        Ok(engine::Event::Log { line }) => println!("LOG {line}"),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(_) => break,
                    },
                    _ = tokio::signal::ctrl_c() => break,
                }
            }
            engine.node().shutdown().await;
        }
        Some("guest") => {
            // Wie das Handy: guest <TICKET> <DATEI>... (BEAMLINK_RELAY_ONLY=1 erzwingt Relay)
            let Some(ticket) = args.get(1) else { bail!("Ticket fehlt") };
            let files: Vec<_> = args[2..].iter().map(|p| engine::Source::Path(p.into())).collect();
            let node = net::Node::spawn(iroh::SecretKey::generate()).await?;
            let data = std::env::temp_dir().join(format!("beamlink-guest-{}", std::process::id()));
            let me = engine::Peer { name: "CLI-Gast".into(), platform: "test".into() };
            let engine = engine::Engine::start(node, &data, engine::Role::Guest, me, data.join("dl")).await?;
            let mut events = engine.subscribe();
            let view = engine.pair(ticket).await?;
            println!("GEKOPPELT {}", serde_json::to_string(&view)?);
            let started = std::time::Instant::now();
            engine.send(files).await?;
            loop {
                match tokio::time::timeout(std::time::Duration::from_secs(120), events.recv()).await {
                    Ok(Ok(engine::Event::Transfer { transfer })) => {
                        println!("TRANSFER {} {}/{} {:?}", transfer.label, transfer.done, transfer.bytes, transfer.state);
                        if matches!(transfer.state, engine::TransferState::Done | engine::TransferState::Failed) {
                            let secs = started.elapsed().as_secs_f64();
                            println!("FERTIG nach {secs:.1} s, {:.1} Mbit/s", transfer.bytes as f64 * 8.0 / secs / 1e6);
                            break;
                        }
                    }
                    Ok(Ok(engine::Event::Log { line })) => println!("LOG {line}"),
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) => break,
                    Err(_) => bail!("120 s ohne Fortschritt"),
                }
            }
            engine.node().shutdown().await;
        }
        Some("decode") => {
            let Some(ticket) = args.get(1) else {
                bail!("Ticket fehlt");
            };
            let addr = net::decode_ticket(ticket)?;
            println!("endpoint: {}", addr.id);
            for a in &addr.addrs {
                println!("  {a:?}");
            }
        }
        _ => bail!("Nutzung: beamlink-bench listen | run <TICKET> [MB] | decode <TICKET>"),
    }
    Ok(())
}
