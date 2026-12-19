import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./App.css";

type NodeInfo = {
  endpoint_id: string;
  ticket: string;
  relay_url: string | null;
  direct_addrs: string[];
  hosts_relay: boolean;
};

type PathRun = {
  path_kind: string;
  remote_addr: string;
  saw_direct: boolean;
  rtt_ms: number;
  connect_ms: number;
  bytes: number;
  upload_mbps: number;
  download_mbps: number;
};

type BenchReport = {
  best: PathRun | null;
  best_error: string | null;
  relay: PathRun | null;
  relay_error: string | null;
};

function RunCard({ title, run, error }: { title: string; run: PathRun | null; error: string | null }) {
  return (
    <section className="card">
      <h3>{title}</h3>
      {error && <p className="error">{error}</p>}
      {run && (
        <dl>
          <dt>Pfad</dt>
          <dd className={run.path_kind === "direct" ? "ok" : "warn"}>
            {run.path_kind === "direct" ? "direkt" : run.path_kind}
          </dd>
          <dt>Upload</dt>
          <dd>{run.upload_mbps.toFixed(1)} Mbit/s</dd>
          <dt>Download</dt>
          <dd>{run.download_mbps.toFixed(1)} Mbit/s</dd>
          <dt>RTT</dt>
          <dd>{run.rtt_ms.toFixed(0)} ms</dd>
          <dt>Verbindungsaufbau</dt>
          <dd>{run.connect_ms.toFixed(0)} ms</dd>
        </dl>
      )}
    </section>
  );
}

function App() {
  const [info, setInfo] = useState<NodeInfo | null>(null);
  const [infoError, setInfoError] = useState("");
  const [ticket, setTicket] = useState("");
  const [megabytes, setMegabytes] = useState(50);
  const [running, setRunning] = useState(false);
  const [report, setReport] = useState<BenchReport | null>(null);
  const [benchError, setBenchError] = useState("");
  const [log, setLog] = useState<string[]>([]);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    invoke<NodeInfo>("net_info").then(setInfo).catch((e) => setInfoError(String(e)));
    const unlisten = listen<string>("net-log", (e) =>
      setLog((l) => [`${new Date().toLocaleTimeString()}  ${e.payload}`, ...l].slice(0, 50)),
    );
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  async function runBench() {
    setRunning(true);
    setReport(null);
    setBenchError("");
    try {
      setReport(await invoke<BenchReport>("net_bench", { ticket: ticket.trim(), megabytes }));
    } catch (e) {
      setBenchError(String(e));
    } finally {
      setRunning(false);
      // Das Relay kann sich durch die Messung geändert haben (Übernahme vom PC).
      invoke<NodeInfo>("net_info").then(setInfo).catch(() => {});
    }
  }

  async function copyTicket() {
    if (!info) return;
    await navigator.clipboard.writeText(info.ticket);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  }

  return (
    <main className="container">
      <h1>
        Beam<span className="accent">Link</span>
      </h1>
      <p className="subtitle">Verbindungstest · Meilenstein 2</p>

      <section className="card">
        <h3>Dieses Gerät</h3>
        {infoError && <p className="error">{infoError}</p>}
        {!info && !infoError && <p className="muted">Netzwerk startet …</p>}
        {info && (
          <>
            <dl>
              <dt>ID</dt>
              <dd className="mono">{info.endpoint_id.slice(0, 16)}…</dd>
              <dt>Relay</dt>
              <dd className="mono">{info.relay_url ?? "keins"}</dd>
              <dt>Relay-Art</dt>
              <dd className={info.hosts_relay ? "ok" : "warn"}>
                {info.hosts_relay ? "eigenes (Tunnel)" : "öffentlich/übernommen"}
              </dd>
            </dl>
            <textarea className="mono ticket" readOnly value={info.ticket} rows={3} />
            <button onClick={copyTicket}>{copied ? "Kopiert" : "Ticket kopieren"}</button>
          </>
        )}
      </section>

      <section className="card">
        <h3>Gegenstelle testen</h3>
        <textarea
          id="ticket-input"
          className="mono ticket"
          placeholder="Ticket der Gegenstelle (beam1…)"
          value={ticket}
          onChange={(e) => setTicket(e.currentTarget.value)}
          rows={3}
        />
        <div className="row">
          <label>
            Datenmenge
            <select value={megabytes} onChange={(e) => setMegabytes(Number(e.currentTarget.value))}>
              {[10, 50, 200, 1000].map((mb) => (
                <option key={mb} value={mb}>
                  {mb} MB
                </option>
              ))}
            </select>
          </label>
          <button id="bench-button" disabled={running || !ticket.trim()} onClick={runBench}>
            {running ? "Messe …" : "Messen"}
          </button>
        </div>
        {benchError && <p className="error">{benchError}</p>}
      </section>

      {report && (
        <div className="results">
          <RunCard title="Bester Pfad" run={report.best} error={report.best_error} />
          <RunCard title="Nur Relay" run={report.relay} error={report.relay_error} />
        </div>
      )}

      {log.length > 0 && (
        <section className="card">
          <h3>Ereignisse</h3>
          <pre className="log">{log.join("\n")}</pre>
        </section>
      )}
    </main>
  );
}

export default App;
