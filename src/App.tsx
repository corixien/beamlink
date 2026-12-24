import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  android,
  api,
  formatBytes,
  onBeamEvent,
  onReady,
  type AppInfo,
  type Overview,
  type SessionView,
  type SharedFile,
  type TransferView,
} from "./api";
import { I18nContext, dictionaries, systemLang, useT, type Lang } from "./i18n";
import "./App.css";

type Toast = { id: number; text: string; tone: "ok" | "error" };
type ReceivedText = { id: number; from: string; text: string; at: Date };

// ---------------------------------------------------------------------------------------
// Kleine Bausteine

function Logo() {
  return (
    <div className="flex items-center gap-2.5">
      <div className="relative h-9 w-9 rounded-xl bg-gradient-to-br from-beam-400 to-blue-600 glow">
        <svg viewBox="0 0 24 24" className="absolute inset-0 m-auto h-5 w-5 text-white" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
          <path d="M4 12h10M10 6l6 6-6 6" />
          <path d="M19 5v14" opacity=".7" />
        </svg>
      </div>
      <span className="text-xl font-semibold tracking-tight">
        Beam<span className="text-beam-500 dark:text-beam-400 dark:text-glow">Link</span>
      </span>
    </div>
  );
}

function Card({ children, className = "" }: { children: React.ReactNode; className?: string }) {
  return (
    <motion.section
      layout
      initial={{ opacity: 0, y: 12 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -8 }}
      transition={{ duration: 0.25 }}
      className={`rounded-2xl border border-slate-200 bg-white/80 p-5 shadow-sm backdrop-blur dark:border-slate-800 dark:bg-slate-900/70 ${className}`}
    >
      {children}
    </motion.section>
  );
}

function Button({
  children,
  onClick,
  variant = "primary",
  disabled,
  className = "",
  title,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  variant?: "primary" | "ghost" | "danger";
  disabled?: boolean;
  className?: string;
  title?: string;
}) {
  const styles = {
    primary:
      "bg-beam-500 text-white hover:bg-beam-400 dark:bg-beam-500/90 dark:hover:bg-beam-400 shadow-[0_0_24px_rgb(34_211_238/0.35)]",
    ghost:
      "border border-slate-300 text-slate-700 hover:border-beam-400 hover:text-beam-600 dark:border-slate-700 dark:text-slate-200 dark:hover:border-beam-400 dark:hover:text-beam-300",
    danger: "border border-rose-300 text-rose-600 hover:bg-rose-50 dark:border-rose-900 dark:text-rose-400 dark:hover:bg-rose-950/40",
  }[variant];
  return (
    <motion.button
      whileTap={{ scale: 0.96 }}
      title={title}
      disabled={disabled}
      onClick={onClick}
      className={`inline-flex items-center justify-center gap-2 rounded-xl px-4 py-2.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-40 ${styles} ${className}`}
    >
      {children}
    </motion.button>
  );
}

function Icon({ d, className = "h-5 w-5" }: { d: string; className?: string }) {
  return (
    <svg viewBox="0 0 24 24" className={className} fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <path d={d} />
    </svg>
  );
}

const icons = {
  file: "M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  text: "M4 6h16M4 12h16M4 18h10",
  scan: "M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M7 12h10",
  gear: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z",
  up: "M12 19V5M5 12l7-7 7 7",
  down: "M12 5v14M5 12l7 7 7-7",
  phone: "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM11 18h2",
  pc: "M3 4h18v12H3zM8 20h8M12 16v4",
  clipboard: "M9 4h6v3H9zM8 5H6a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-2",
};

// ---------------------------------------------------------------------------------------
// Übertragungen

function useRates(transfers: TransferView[]) {
  const samples = useRef(new Map<number, { t: number; done: number; rate: number }>());
  return useMemo(() => {
    const now = performance.now();
    const out = new Map<number, number>();
    for (const tr of transfers) {
      const prev = samples.current.get(tr.id);
      if (!prev) {
        samples.current.set(tr.id, { t: now, done: tr.done, rate: 0 });
        continue;
      }
      const dt = (now - prev.t) / 1000;
      if (dt >= 0.8) {
        const inst = Math.max(0, (tr.done - prev.done) / dt);
        const rate = prev.rate ? prev.rate * 0.6 + inst * 0.4 : inst;
        samples.current.set(tr.id, { t: now, done: tr.done, rate });
      }
      out.set(tr.id, samples.current.get(tr.id)!.rate);
    }
    return out;
  }, [transfers]);
}

function TransferItem({ tr, rate, desktop }: { tr: TransferView; rate: number; desktop: boolean }) {
  const t = useT();
  const pct = tr.bytes > 0 ? Math.min(100, (tr.done / tr.bytes) * 100) : tr.state === "done" ? 100 : 0;
  const stateLabel = {
    preparing: t.stPreparing,
    waiting: t.stWaiting,
    running: t.stRunning,
    retrying: t.stRetrying,
    done: t.stDone,
    failed: t.stFailed,
  }[tr.state];
  const active = tr.state === "running" || tr.state === "retrying" || tr.state === "preparing";
  const open = tr.state !== "done" && tr.state !== "failed";
  const eta = active && rate > 0 ? Math.max(0, (tr.bytes - tr.done) / rate) : null;
  const tone =
    tr.state === "done"
      ? "text-emerald-600 dark:text-emerald-400"
      : tr.state === "failed"
        ? "text-rose-600 dark:text-rose-400"
        : "text-beam-600 dark:text-beam-300";

  return (
    <motion.li layout initial={{ opacity: 0, x: 12 }} animate={{ opacity: 1, x: 0 }} exit={{ opacity: 0, x: -12 }} className="rounded-xl border border-slate-200 p-3.5 dark:border-slate-800">
      <div className="flex items-start gap-3">
        <div className={`mt-0.5 rounded-lg p-1.5 ${tr.direction === "send" ? "bg-blue-500/10 text-blue-500" : "bg-beam-500/10 text-beam-500"}`}>
          <Icon d={tr.direction === "send" ? icons.up : icons.down} className="h-4 w-4" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline justify-between gap-2">
            <p className="truncate font-medium">{tr.label}</p>
            <span className={`shrink-0 text-xs font-medium ${tone}`}>
              {stateLabel}
              {active && tr.bytes > 0 && ` ${Math.floor(pct)} %`}
            </span>
          </div>
          <p className="text-xs text-slate-500 dark:text-slate-400">
            {tr.direction === "send" ? t.sent : t.received} · {tr.files > 1 ? `${tr.files} ${t.files} · ` : ""}
            {formatBytes(tr.done)} / {formatBytes(tr.bytes)}
            {active && rate > 0 && ` · ${formatBytes(rate)}/s`}
            {eta !== null && eta > 2 && ` · ${eta > 90 ? `${Math.round(eta / 60)} min` : `${Math.round(eta)} s`}`}
          </p>
          {tr.state !== "done" && tr.state !== "failed" && (
            <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-800">
              <motion.div
                className="h-full rounded-full bg-gradient-to-r from-beam-400 to-blue-500 shadow-[0_0_12px_rgb(34_211_238/0.6)]"
                animate={{ width: `${tr.state === "waiting" ? 6 : Math.max(2, pct)}%` }}
                transition={{ ease: "easeOut", duration: 0.4 }}
              />
            </div>
          )}
          {open && (
            <button className="mt-2 text-xs font-medium text-slate-500 hover:text-rose-500" onClick={() => api.cancel(tr.id)}>
              {t.cancel}
            </button>
          )}
          {tr.error && <p className="mt-1.5 text-xs text-rose-600 dark:text-rose-400">{tr.error}</p>}
          {tr.saved_to && (
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <code className="min-w-0 max-w-full break-all text-xs text-slate-500 dark:text-slate-400">{tr.saved_to}</code>
              {desktop && (
                <>
                  <button className="text-xs font-medium text-beam-600 hover:underline dark:text-beam-300" onClick={() => openPath(tr.saved_to!).catch(() => {})}>
                    {t.open}
                  </button>
                  <button className="text-xs font-medium text-beam-600 hover:underline dark:text-beam-300" onClick={() => revealItemInDir(tr.saved_to!).catch(() => {})}>
                    {t.showInFolder}
                  </button>
                </>
              )}
            </div>
          )}
        </div>
      </div>
    </motion.li>
  );
}

// ---------------------------------------------------------------------------------------
// Einstellungen

function SettingsPanel({
  info,
  overview,
  lang,
  onClose,
  onLanguage,
  onInfo,
  toast,
}: {
  info: AppInfo;
  overview: Overview | null;
  lang: string | null;
  onClose: () => void;
  onLanguage: (l: string | null) => void;
  onInfo: () => void;
  toast: (text: string, tone?: "ok" | "error") => void;
}) {
  const t = useT();
  const desktop = info.role === "host";
  const [autostart, setAutostart] = useState<boolean | null>(null);

  useEffect(() => {
    if (!desktop) return;
    import("@tauri-apps/plugin-autostart").then((m) => m.isEnabled().then(setAutostart)).catch(() => {});
  }, [desktop]);

  async function toggleAutostart() {
    const m = await import("@tauri-apps/plugin-autostart");
    try {
      if (autostart) await m.disable();
      else await m.enable();
      setAutostart(await m.isEnabled());
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function chooseFolder() {
    const dir = await openDialog({ directory: true, multiple: false, defaultPath: info.download_dir });
    if (typeof dir === "string") {
      await api.setDownloadDir(dir).catch((e) => toast(String(e), "error"));
      onInfo();
    }
  }

  return (
    <motion.div className="fixed inset-0 z-40 flex justify-end bg-slate-950/40 backdrop-blur-sm" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} onClick={onClose}>
      <motion.aside
        className="safe-top safe-bottom h-full w-full max-w-sm overflow-y-auto border-l border-slate-200 bg-white p-6 dark:border-slate-800 dark:bg-slate-900"
        initial={{ x: 40 }}
        animate={{ x: 0 }}
        exit={{ x: 40 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-6 flex items-center justify-between">
          <h2 className="text-lg font-semibold">{t.settings}</h2>
          <Button variant="ghost" onClick={onClose}>
            {t.close}
          </Button>
        </div>

        <div className="space-y-6 text-sm">
          <div>
            <p className="mb-2 font-medium">{t.language}</p>
            <select
              value={lang ?? ""}
              onChange={(e) => onLanguage(e.target.value || null)}
              className="w-full rounded-xl border border-slate-300 bg-transparent px-3 py-2.5 dark:border-slate-700"
            >
              <option value="">{t.langSystem}</option>
              <option value="de">Deutsch</option>
              <option value="en">English</option>
            </select>
          </div>

          <div>
            <p className="mb-2 font-medium">{t.downloadFolder}</p>
            <code className="block break-all rounded-xl bg-slate-100 px-3 py-2.5 text-xs dark:bg-slate-800">{info.download_dir}</code>
            {desktop && (
              <div className="mt-2 flex gap-2">
                <Button variant="ghost" onClick={chooseFolder}>
                  {t.change}
                </Button>
                {info.custom_download_dir && (
                  <Button
                    variant="ghost"
                    onClick={async () => {
                      await api.setDownloadDir(null);
                      onInfo();
                    }}
                  >
                    {t.reset}
                  </Button>
                )}
              </div>
            )}
          </div>

          {desktop && autostart !== null && (
            <label className="flex cursor-pointer items-start justify-between gap-4">
              <span>
                <span className="block font-medium">{t.autostart}</span>
                <span className="text-xs text-slate-500 dark:text-slate-400">{t.autostartHint}</span>
              </span>
              <input type="checkbox" checked={autostart} onChange={toggleAutostart} className="mt-1 h-5 w-5 accent-cyan-500" />
            </label>
          )}

          {overview && desktop && (
            <div>
              <p className="mb-1 font-medium">{overview.relay_hosted ? t.relayOwn : t.relayPublic}</p>
              <p className="text-xs text-slate-500 dark:text-slate-400">{overview.relay_hosted ? t.relayOwnHint : t.relayPublicHint}</p>
              {overview.relay_url && <code className="mt-1 block break-all text-xs text-slate-500">{overview.relay_url}</code>}
            </div>
          )}

          <div className="text-xs text-slate-500 dark:text-slate-400">
            {t.device}: {info.device.name} · {t.version} {info.version}
          </div>
        </div>
      </motion.aside>
    </motion.div>
  );
}

// ---------------------------------------------------------------------------------------
// Hauptansicht

function Main({
  info,
  lang,
  onLanguage,
  onInfo,
}: {
  info: AppInfo;
  lang: string | null;
  onLanguage: (l: string | null) => void;
  onInfo: () => void;
}) {
  const t = useT();
  const desktop = info.role === "host";
  const [overview, setOverview] = useState<Overview | null>(null);
  const [startError, setStartError] = useState("");
  const [transfers, setTransfers] = useState<TransferView[]>([]);
  const [texts, setTexts] = useState<ReceivedText[]>([]);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [showSettings, setShowSettings] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [textDraft, setTextDraft] = useState("");
  const [showText, setShowText] = useState(false);
  const [pasteTicket, setPasteTicket] = useState("");
  const [showPaste, setShowPaste] = useState(false);
  const [pairing, setPairing] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [pending, setPending] = useState<SharedFile[]>([]);
  const nextId = useRef(1);
  const rates = useRates(transfers);
  const session: SessionView = overview?.session ?? { connected: false, peer: null, reconnecting: false, path: null };

  // Android: Benachrichtigung zeigt den Stand und hält das Gerät während der Sitzung wach.
  const running = transfers.filter((x) => x.state !== "done" && x.state !== "failed");
  const runningBytes = running.reduce((n, x) => n + x.bytes, 0);
  const status = running.length
    ? `${t.notifTransfer} ${runningBytes ? Math.floor((running.reduce((n, x) => n + x.done, 0) / runningBytes) * 100) : 0} %`
    : session.connected
      ? `${t.notifConnected} ${session.peer?.name ?? ""}`
      : t.notifIdle;
  // Auch die Bytes beobachten, damit die Wachhalte-Sperre bei langen Übertragungen erneuert wird.
  const runningDone = Math.floor(running.reduce((n, x) => n + x.done, 0) / (4 * 1024 * 1024));
  useEffect(() => {
    android.setStatus(session.connected, status);
  }, [session.connected, status, runningDone]);

  const toast = useCallback((text: string, tone: "ok" | "error" = "ok") => {
    const id = nextId.current++;
    setToasts((l) => [...l, { id, text, tone }]);
    setTimeout(() => setToasts((l) => l.filter((x) => x.id !== id)), tone === "error" ? 6000 : 2500);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const o = await api.overview();
      setOverview(o);
      setTransfers(o.transfers);
      setStartError("");
    } catch (e) {
      setStartError(String(e));
    }
  }, []);

  useEffect(() => {
    refresh();
    const subs = [
      onReady(refresh),
      onBeamEvent((e) => {
        if (e.kind === "session") {
          setOverview((o) => (o ? { ...o, session: e.state } : o));
          // Neuer QR-Code bzw. Status nach Kopplung/Trennung
          refresh();
        } else if (e.kind === "transfer") {
          setTransfers((list) => {
            const i = list.findIndex((x) => x.id === e.transfer.id);
            if (i === -1) return [e.transfer, ...list];
            const copy = list.slice();
            copy[i] = e.transfer;
            return copy;
          });
        } else if (e.kind === "text") {
          setTexts((l) => [{ id: nextId.current++, from: e.from, text: e.text, at: new Date() }, ...l].slice(0, 20));
          toast(t.copiedToClipboard);
        }
      }),
    ];
    return () => subs.forEach((p) => p.then((f) => f()));
  }, [refresh, toast, t]);

  // Android: Dateien aus Auswahl oder Teilen-Menü, geteilter Text
  const [pendingTexts, setPendingTexts] = useState<string[]>([]);
  useEffect(() => {
    if (!android.available()) return;
    window.__beamlinkText = (text: string) => setPendingTexts((p) => [...p, text]);
    android.listen((files) => setPending((p) => [...p, ...files]));
  }, []);

  useEffect(() => {
    if (pendingTexts.length === 0 || !session.connected) return;
    const texts = pendingTexts;
    setPendingTexts([]);
    texts.forEach((x) => api.sendText(x).then(() => toast(t.textSent)).catch((e) => toast(String(e), "error")));
  }, [pendingTexts, session.connected, toast, t]);

  useEffect(() => {
    if (pending.length === 0 || !session.connected) return;
    const files = pending;
    setPending([]);
    api.sendFiles(android.toPaths(files)).catch((e) => toast(String(e), "error"));
  }, [pending, session.connected, toast]);

  // Desktop: Drag & Drop
  useEffect(() => {
    if (!desktop) return;
    const unlisten = getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === "enter" || e.payload.type === "over") setDragging(true);
      else if (e.payload.type === "leave") setDragging(false);
      else if (e.payload.type === "drop") {
        setDragging(false);
        if (e.payload.paths.length) {
          api.sendFiles(e.payload.paths).catch((err) => toast(String(err), "error"));
        }
      }
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [desktop, toast]);

  async function pickFiles(directory: boolean) {
    if (android.available()) {
      android.pickFiles();
      return;
    }
    const sel = await openDialog({ multiple: true, directory });
    const paths = Array.isArray(sel) ? sel : sel ? [sel] : [];
    if (paths.length) api.sendFiles(paths).catch((e) => toast(String(e), "error"));
  }

  async function doPair(ticket: string) {
    setPairing(true);
    try {
      await api.pair(ticket);
      setShowPaste(false);
      setPasteTicket("");
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    } finally {
      setPairing(false);
    }
  }

  async function scan() {
    const plugin = await import("@tauri-apps/plugin-barcode-scanner");
    try {
      let perm = await plugin.checkPermissions();
      if (perm !== "granted") perm = await plugin.requestPermissions();
      if (perm !== "granted") throw new Error("Kamera nicht erlaubt");
      // Kamera läuft hinter der durchsichtigen Oberfläche; die Scan-Ansicht lässt nur
      // ein Sichtfenster frei.
      setScanning(true);
      document.documentElement.classList.add("scanning");
      const res = await plugin.scan({ formats: [plugin.Format.QRCode], windowed: true });
      stopScanView();
      if (res?.content) await doPair(res.content);
    } catch (e) {
      stopScanView();
      if (!String(e).toLowerCase().includes("cancel")) toast(`${t.scanFailed}: ${e}`, "error");
    }
  }

  function stopScanView() {
    setScanning(false);
    document.documentElement.classList.remove("scanning");
  }

  async function cancelScan() {
    const plugin = await import("@tauri-apps/plugin-barcode-scanner");
    await plugin.cancel().catch(() => {});
    stopScanView();
  }

  async function sendText(text: string) {
    if (!text.trim()) return;
    try {
      await api.sendText(text);
      setTextDraft("");
      setShowText(false);
      toast(t.textSent);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function sendClipboard() {
    const text = await readText().catch(() => "");
    if (text) sendText(text);
  }

  const finished = transfers.some((x) => x.state === "done" || x.state === "failed");

  // ----- Teile der Ansicht -----

  const pairingCard = desktop ? (
    <Card key="qr" className="text-center">
      <h2 className="text-lg font-semibold">{t.scanTitle}</h2>
      <p className="mt-1 text-sm text-slate-500 dark:text-slate-400">{t.scanHint}</p>
      <div className="mx-auto mt-5 w-full max-w-[280px]">
        {overview?.qr_svg ? (
          <motion.div
            initial={{ scale: 0.92, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            className="qr rounded-2xl bg-white p-2 glow"
            dangerouslySetInnerHTML={{ __html: overview.qr_svg }}
          />
        ) : (
          <div className="flex aspect-square items-center justify-center rounded-2xl border border-dashed border-slate-300 text-sm text-slate-400 dark:border-slate-700">
            {startError ? t.startFailed : t.starting}
          </div>
        )}
      </div>
      {overview && (
        <div className="mt-4 flex flex-col items-center gap-3">
          <span
            className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium ${
              overview.relay_hosted ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400" : "bg-amber-500/10 text-amber-600 dark:text-amber-400"
            }`}
            title={overview.relay_hosted ? t.relayOwnHint : t.relayPublicHint}
          >
            <span className={`h-1.5 w-1.5 rounded-full ${overview.relay_hosted ? "bg-emerald-500" : "bg-amber-500"}`} />
            {overview.relay_hosted ? t.relayOwn : t.relayPublic}
          </span>
          {overview.ticket && (
            <button
              className="text-xs text-slate-500 hover:text-beam-600 dark:hover:text-beam-300"
              onClick={async () => {
                await writeText(overview.ticket!);
                toast(t.copied);
              }}
            >
              {t.copyCode}
            </button>
          )}
        </div>
      )}
      {startError && <p className="mt-3 text-xs text-rose-500">{startError}</p>}
    </Card>
  ) : (
    <Card key="scan" className="text-center">
      <div className="mx-auto mb-4 flex h-16 w-16 items-center justify-center rounded-2xl bg-beam-500/10 text-beam-500 glow">
        <Icon d={icons.pc} className="h-8 w-8" />
      </div>
      <h2 className="text-lg font-semibold">{t.guestTitle}</h2>
      <p className="mt-1 text-sm text-slate-500 dark:text-slate-400">{t.guestHint}</p>
      <div className="mt-5 flex flex-col gap-3">
        <Button onClick={scan} disabled={pairing} className="py-3.5 text-base">
          <Icon d={icons.scan} /> {pairing ? t.connecting : t.scan}
        </Button>
        <button className="text-sm text-slate-500 hover:text-beam-600 dark:hover:text-beam-300" onClick={() => setShowPaste((v) => !v)}>
          {t.pasteCode}
        </button>
        <AnimatePresence>
          {showPaste && (
            <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: "auto", opacity: 1 }} exit={{ height: 0, opacity: 0 }} className="flex flex-col gap-2 overflow-hidden">
              <textarea
                value={pasteTicket}
                onChange={(e) => setPasteTicket(e.target.value)}
                placeholder={t.pastePlaceholder}
                rows={3}
                className="w-full rounded-xl border border-slate-300 bg-transparent p-3 font-mono text-xs dark:border-slate-700"
              />
              <Button variant="ghost" disabled={!pasteTicket.trim() || pairing} onClick={() => doPair(pasteTicket)}>
                {pairing ? t.connecting : t.connect}
              </Button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
      {(pending.length > 0 || pendingTexts.length > 0) && (
        <div className="mt-5 rounded-xl bg-beam-500/10 p-3 text-left text-sm">
          <p className="font-medium">
            {t.pendingShared}: {pending.length + pendingTexts.length}
          </p>
          <p className="text-xs text-slate-500 dark:text-slate-400">{t.pendingSharedHint}</p>
        </div>
      )}
    </Card>
  );

  const connectedCard = (
    <Card key="connected">
      <div className="flex items-center gap-3">
        <div className="relative flex h-12 w-12 items-center justify-center rounded-2xl bg-beam-500/10 text-beam-500">
          <Icon d={session.peer?.platform === "android" ? icons.phone : icons.pc} className="h-6 w-6" />
          <span className={`absolute -right-0.5 -top-0.5 h-3 w-3 rounded-full ring-2 ring-white dark:ring-slate-900 ${session.reconnecting ? "bg-amber-400" : "bg-emerald-400"}`} />
        </div>
        <div className="min-w-0 flex-1">
          <p className="text-xs text-slate-500 dark:text-slate-400">{session.reconnecting ? t.reconnecting : t.connectedWith}</p>
          <p className="truncate font-semibold">{session.peer?.name}</p>
          {session.path && (
            <p
              className={`mt-0.5 text-xs ${session.path === "direct" ? "text-emerald-600 dark:text-emerald-400" : "text-amber-600 dark:text-amber-400"}`}
              title={session.path === "direct" ? t.pathDirectHint : t.pathRelayHint}
            >
              {session.path === "direct" ? t.pathDirect : t.pathRelay}
            </p>
          )}
        </div>
        <Button variant="danger" onClick={() => api.disconnect()}>
          {t.disconnect}
        </Button>
      </div>

      {desktop && (
        <motion.div
          animate={{ scale: dragging ? 1.02 : 1 }}
          className={`mt-5 flex flex-col items-center justify-center rounded-2xl border-2 border-dashed px-4 py-8 text-center transition ${
            dragging ? "border-beam-400 bg-beam-500/10 glow" : "border-slate-300 dark:border-slate-700"
          }`}
        >
          <Icon d={icons.up} className={`h-7 w-7 ${dragging ? "text-beam-400" : "text-slate-400"}`} />
          <p className="mt-2 text-sm text-slate-500 dark:text-slate-400">{dragging ? t.dropActive : t.dropHere}</p>
        </motion.div>
      )}

      <div className={`mt-4 grid gap-2 ${desktop ? "grid-cols-3" : "grid-cols-2"}`}>
        <Button onClick={() => pickFiles(false)} className="py-3">
          <Icon d={icons.file} /> {t.sendFiles}
        </Button>
        {desktop && (
          <Button variant="ghost" onClick={() => pickFiles(true)} className="py-3">
            <Icon d={icons.folder} /> {t.sendFolder}
          </Button>
        )}
        <Button variant="ghost" onClick={() => setShowText((v) => !v)} className="py-3">
          <Icon d={icons.text} /> {t.sendText}
        </Button>
      </div>

      <AnimatePresence>
        {showText && (
          <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: "auto", opacity: 1 }} exit={{ height: 0, opacity: 0 }} className="overflow-hidden">
            <textarea
              autoFocus
              value={textDraft}
              onChange={(e) => setTextDraft(e.target.value)}
              placeholder={t.textPlaceholder}
              rows={3}
              className="mt-4 w-full rounded-xl border border-slate-300 bg-transparent p-3 text-sm dark:border-slate-700"
            />
            <div className="mt-2 flex justify-between gap-2">
              <Button variant="ghost" onClick={sendClipboard}>
                <Icon d={icons.clipboard} className="h-4 w-4" /> {t.sendClipboard}
              </Button>
              <Button disabled={!textDraft.trim()} onClick={() => sendText(textDraft)}>
                {t.send}
              </Button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      <p className="mt-4 text-center text-xs text-slate-400">{t.sessionHint}</p>
    </Card>
  );

  const textsCard = texts.length > 0 && (
    <Card key="texts">
      <h3 className="mb-3 font-semibold">{t.receivedTexts}</h3>
      <ul className="space-y-2">
        {texts.map((x) => (
          <li key={x.id} className="rounded-xl bg-slate-100 p-3 text-sm dark:bg-slate-800/70">
            <p className="whitespace-pre-wrap break-words">{x.text}</p>
            <div className="mt-1.5 flex items-center justify-between text-xs text-slate-500">
              <span>
                {x.from} · {x.at.toLocaleTimeString()}
              </span>
              <button
                className="font-medium text-beam-600 dark:text-beam-300"
                onClick={async () => {
                    await writeText(x.text);
                  toast(t.copiedToClipboard);
                }}
              >
                {t.copy}
              </button>
            </div>
          </li>
        ))}
      </ul>
    </Card>
  );

  const transfersCard = (
    <Card key="transfers">
      <div className="mb-3 flex items-center justify-between">
        <h3 className="font-semibold">{t.transfers}</h3>
        {finished && (
          <button
            className="text-xs text-slate-500 hover:text-beam-600 dark:hover:text-beam-300"
            onClick={async () => {
              await api.clearFinished();
              setTransfers((l) => l.filter((x) => x.state !== "done" && x.state !== "failed"));
            }}
          >
            {t.clearFinished}
          </button>
        )}
      </div>
      {transfers.length === 0 ? (
        <p className="py-6 text-center text-sm text-slate-400">{t.noTransfers}</p>
      ) : (
        <ul className="space-y-2.5">
          <AnimatePresence initial={false}>
            {transfers.map((tr) => (
              <TransferItem key={tr.id} tr={tr} rate={rates.get(tr.id) ?? 0} desktop={desktop} />
            ))}
          </AnimatePresence>
        </ul>
      )}
    </Card>
  );

  if (scanning) {
    return (
      <div className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-6 overflow-hidden px-6 text-white">
        <p className="relative z-10 text-center text-lg font-semibold">{t.guestTitle}</p>
        <div className="relative z-0 aspect-square w-[min(72vw,60vh)] rounded-3xl border-2 border-beam-400 shadow-[0_0_0_200vmax_rgba(2,6,23,0.94),0_0_40px_rgba(34,211,238,0.6)]">
          <motion.div
            className="absolute inset-x-4 h-0.5 rounded-full bg-beam-300 shadow-[0_0_16px_rgba(34,211,238,0.9)]"
            initial={{ top: "8%" }}
            animate={{ top: ["8%", "92%", "8%"] }}
            transition={{ duration: 2.4, repeat: Infinity, ease: "easeInOut" }}
          />
        </div>
        <p className="relative z-10 text-center text-sm text-slate-300">{t.guestHint}</p>
        <Button variant="ghost" onClick={cancelScan} className="relative z-10 !text-white">
          {t.close}
        </Button>
      </div>
    );
  }

  return (
    <div className="backdrop-glow min-h-full">
      <div className="safe-top safe-bottom mx-auto flex min-h-full max-w-5xl flex-col px-4 sm:px-6">
        <header className="flex items-center justify-between py-3">
          <Logo />
          <button
            aria-label={t.settings}
            className="rounded-xl p-2 text-slate-500 hover:bg-slate-200/60 hover:text-beam-600 dark:hover:bg-slate-800 dark:hover:text-beam-300"
            onClick={() => setShowSettings(true)}
          >
            <Icon d={icons.gear} />
          </button>
        </header>
        <p className="mb-5 text-sm text-slate-500 dark:text-slate-400">{t.tagline}</p>

        <div className={`grid flex-1 grid-cols-1 gap-5 ${desktop ? "md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]" : ""}`}>
          <div className="space-y-5">
            <AnimatePresence mode="popLayout">{session.connected ? connectedCard : pairingCard}</AnimatePresence>
            {!desktop && textsCard}
          </div>
          <div className="space-y-5">
            {transfersCard}
            {desktop && textsCard}
          </div>
        </div>
      </div>

      <div className="pointer-events-none fixed inset-x-0 bottom-6 z-50 flex flex-col items-center gap-2 px-4">
        <AnimatePresence>
          {toasts.map((x) => (
            <motion.div
              key={x.id}
              initial={{ opacity: 0, y: 12, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 8 }}
              className={`pointer-events-auto max-w-md rounded-xl px-4 py-2.5 text-sm shadow-lg ${
                x.tone === "error" ? "bg-rose-600 text-white" : "bg-slate-900 text-white dark:bg-white dark:text-slate-900"
              }`}
            >
              {x.text}
            </motion.div>
          ))}
        </AnimatePresence>
      </div>

      <AnimatePresence>
        {showSettings && (
          <SettingsPanel
            info={info}
            overview={overview}
            lang={lang}
            onClose={() => setShowSettings(false)}
            onLanguage={onLanguage}
            onInfo={onInfo}
            toast={toast}
          />
        )}
      </AnimatePresence>
    </div>
  );
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [lang, setLang] = useState<string | null>(null);

  const loadInfo = useCallback(() => {
    api.appInfo().then((i) => {
      setInfo(i);
      setLang(i.language);
    });
  }, []);

  useEffect(loadInfo, [loadInfo]);

  const effective: Lang = lang === "de" || lang === "en" ? lang : systemLang();
  useEffect(() => {
    document.documentElement.lang = effective;
  }, [effective]);

  return (
    <I18nContext.Provider value={dictionaries[effective]}>
      {info && (
        <Main
          info={info}
          lang={lang}
          onLanguage={(l) => {
            setLang(l);
            api.setLanguage(l);
          }}
          onInfo={loadInfo}
        />
      )}
    </I18nContext.Provider>
  );
}
