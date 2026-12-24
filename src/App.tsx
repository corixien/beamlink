import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion } from "framer-motion";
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
import { accents, useAppearance } from "./theme";
import "./App.css";

type Toast = { id: number; text: string; tone: "ok" | "error" };
type ReceivedText = { id: number; from: string; text: string; at: Date };
type Appearance = ReturnType<typeof useAppearance>;

const ANDROID_ROOT = "/storage/emulated/0/";

// ---------------------------------------------------------------------------------------
// Bausteine

const icons = {
  file: "M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  text: "M4 6h16M4 12h16M4 18h10",
  scan: "M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M7 12h10",
  settings: "M4 7h9M19 7h1M4 17h1M11 17h9M16 4.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5zM8 14.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z",
  up: "M12 19V5M5 12l7-7 7 7",
  down: "M12 5v14M5 12l7 7 7-7",
  phone: "M8 2h8a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM11 18h2",
  pc: "M4 5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1zM8 20h8M12 16v4",
  clipboard: "M9 4h6v3H9zM8 5H6a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-2",
  close: "M6 6l12 12M18 6L6 18",
  check: "M5 13l4 4L19 7",
};

function Icon({ d, className = "h-5 w-5" }: { d: string; className?: string }) {
  return (
    <svg viewBox="0 0 24 24" className={className} fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d={d} />
    </svg>
  );
}

/** Zwei verschränkte Kettenglieder, wie im App-Symbol. */
function Mark({ className = "h-10 w-10" }: { className?: string }) {
  return (
    <svg viewBox="0 0 1024 1024" className={`${className} rounded-[28%] bg-black`} aria-hidden>
      <g transform="rotate(-45 512 512)" fill="none" strokeWidth="104">
        <rect x="180" y="384" width="400" height="256" rx="128" stroke="#2f7bff" />
        <rect x="444" y="384" width="400" height="256" rx="128" stroke="#00f08a" />
        <path d="M452 640h0a128 128 0 0 0 128-128" stroke="#000" strokeWidth="164" />
        <path d="M444 640h8a128 128 0 0 0 128-128v-4" stroke="#2f7bff" />
      </g>
    </svg>
  );
}

function Card({ children, className = "" }: { children: React.ReactNode; className?: string }) {
  return (
    <motion.section
      initial={{ opacity: 0, y: 16 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -8 }}
      transition={{ type: "spring", stiffness: 380, damping: 34 }}
      className={`rounded-[28px] bg-surface p-5 ${className}`}
    >
      {children}
    </motion.section>
  );
}

function Button({
  children,
  onClick,
  variant = "filled",
  disabled,
  className = "",
  title,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  variant?: "filled" | "tonal" | "text" | "danger";
  disabled?: boolean;
  className?: string;
  title?: string;
}) {
  const styles = {
    filled: "bg-primary text-on-primary hover:brightness-110",
    tonal: "bg-container text-on-container hover:brightness-125",
    text: "text-primary hover:bg-high",
    danger: "bg-danger/15 text-danger hover:bg-danger/25",
  }[variant];
  return (
    <motion.button
      whileTap={{ scale: 0.95 }}
      title={title}
      disabled={disabled}
      onClick={onClick}
      className={`inline-flex min-h-11 items-center justify-center gap-2 rounded-full px-5 py-2.5 text-sm font-semibold transition disabled:opacity-40 ${styles} ${className}`}
    >
      {children}
    </motion.button>
  );
}

/** Große Aktionskachel: Symbol oben, Beschriftung darunter. */
function Tile({ icon, label, onClick, primary }: { icon: string; label: string; onClick: () => void; primary?: boolean }) {
  return (
    <motion.button
      whileTap={{ scale: 0.94, borderRadius: 18 }}
      onClick={onClick}
      style={{ borderRadius: 28 }}
      className={`flex min-h-24 flex-col items-center justify-center gap-2 px-2 py-4 text-sm font-semibold transition hover:brightness-110 ${
        primary ? "bg-primary text-on-primary" : "bg-container text-on-container"
      }`}
    >
      <Icon d={icon} className="h-7 w-7" />
      {label}
    </motion.button>
  );
}

/** Auswahl aus wenigen Möglichkeiten (Material „segmented button“). */
function Segmented<T extends string>({ value, options, onChange }: { value: T; options: { id: T; label: string }[]; onChange: (v: T) => void }) {
  return (
    <div className="flex gap-1 rounded-full bg-high p-1">
      {options.map((o) => (
        <button
          key={o.id}
          aria-pressed={value === o.id}
          onClick={() => onChange(o.id)}
          className={`min-h-10 flex-1 rounded-full px-3 text-sm font-medium transition ${value === o.id ? "bg-primary text-on-primary" : "text-muted hover:text-fg"}`}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

function Switch({ on, onToggle }: { on: boolean; onToggle: () => void }) {
  return (
    <button
      role="switch"
      aria-checked={on}
      onClick={onToggle}
      className={`relative h-8 w-13 shrink-0 rounded-full border-2 transition ${on ? "border-primary bg-primary" : "border-line bg-high"}`}
    >
      <motion.span
        animate={{ x: on ? 22 : 4, scale: on ? 1 : 0.7 }}
        transition={{ type: "spring", stiffness: 600, damping: 34 }}
        className={`absolute left-0 top-0.5 h-6 w-6 rounded-full ${on ? "bg-on-primary" : "bg-muted"}`}
      />
    </button>
  );
}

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
  const tone = tr.state === "done" ? "text-good" : tr.state === "failed" ? "text-danger" : "text-primary";

  return (
    <motion.li layout initial={{ opacity: 0, scale: 0.95 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: 0.95 }} className="rounded-[22px] bg-high p-3.5">
      <div className="flex items-start gap-3">
        <div className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-2xl ${tr.state === "done" ? "bg-good/15 text-good" : tr.state === "failed" ? "bg-danger/15 text-danger" : "bg-container text-on-container"}`}>
          <Icon d={tr.state === "done" ? icons.check : tr.direction === "send" ? icons.up : icons.down} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <p className="truncate font-semibold">{tr.label}</p>
            {open && (
              <button aria-label={t.cancel} title={t.cancel} className="-m-1.5 shrink-0 rounded-full p-1.5 text-muted hover:text-danger" onClick={() => api.cancel(tr.id)}>
                <Icon d={icons.close} className="h-4 w-4" />
              </button>
            )}
          </div>
          <p className="text-xs text-muted">
            <span className={`font-semibold ${tone}`}>
              {stateLabel}
              {active && tr.bytes > 0 && ` ${Math.floor(pct)} %`}
            </span>{" "}
            · {tr.direction === "send" ? t.sent : t.received} · {tr.files > 1 ? `${tr.files} ${t.files} · ` : ""}
            {open ? `${formatBytes(tr.done)} / ${formatBytes(tr.bytes)}` : formatBytes(tr.bytes)}
            {active && rate > 0 && ` · ${formatBytes(rate)}/s`}
            {eta !== null && eta > 2 && ` · ${eta > 90 ? `${Math.round(eta / 60)} min` : `${Math.round(eta)} s`}`}
          </p>
          {open && (
            <div className="mt-2.5 h-2 overflow-hidden rounded-full bg-line">
              <motion.div
                className="h-full rounded-full bg-primary"
                animate={{ width: `${tr.state === "waiting" ? 6 : Math.max(3, pct)}%` }}
                transition={{ ease: "easeOut", duration: 0.4 }}
              />
            </div>
          )}
          {tr.error && <p className="mt-1.5 text-xs text-danger">{tr.error}</p>}
          {tr.saved_to && (
            <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1">
              <span className="min-w-0 max-w-full break-all text-xs text-muted">{tr.saved_to.replace(ANDROID_ROOT, "")}</span>
              {desktop && (
                <>
                  <button className="text-xs font-semibold text-primary hover:underline" onClick={() => openPath(tr.saved_to!).catch(() => {})}>
                    {t.open}
                  </button>
                  <button className="text-xs font-semibold text-primary hover:underline" onClick={() => revealItemInDir(tr.saved_to!).catch(() => {})}>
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
  look,
  onClose,
  onLanguage,
  onInfo,
  toast,
}: {
  info: AppInfo;
  overview: Overview | null;
  lang: string | null;
  look: Appearance;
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

  const saveFolder = useCallback(
    async (dir: string | null) => {
      try {
        await api.setDownloadDir(dir);
        onInfo();
        toast(t.folderSaved);
      } catch (e) {
        toast(String(e), "error");
      }
    },
    [onInfo, toast, t],
  );

  // Ergebnis der Ordnerauswahl auf Android
  useEffect(() => {
    if (desktop) return;
    window.__beamlinkFolder = (path, error) => {
      if (error) toast(error === "denied" ? t.folderDenied : t.folderUnsupported, "error");
      else if (path) saveFolder(path);
    };
    return () => {
      delete window.__beamlinkFolder;
    };
  }, [desktop, saveFolder, toast, t]);

  async function chooseFolder() {
    if (!desktop) {
      android.pickFolder();
      return;
    }
    const dir = await openDialog({ directory: true, multiple: false, defaultPath: info.download_dir });
    if (typeof dir === "string") saveFolder(dir);
  }

  const shownDir = desktop ? info.download_dir : info.download_dir.replace(ANDROID_ROOT, `${t.internalStorage}/`);
  // Schnellauswahl auf dem Handy; die ersten beiden kann der Ordnerdialog von Android nicht anbieten.
  const presets = ["Download/BeamLink", "Download", "Documents/BeamLink"];

  const section = "rounded-[24px] bg-high p-4";
  const heading = "mb-2.5 text-xs font-bold uppercase tracking-wider text-primary";

  return (
    <motion.div className="fixed inset-0 z-40 flex justify-end bg-black/70" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} onClick={onClose}>
      <motion.aside
        role="dialog"
        aria-label={t.settings}
        className="safe-top safe-bottom h-full w-full max-w-sm overflow-y-auto bg-surface px-4 sm:rounded-l-[28px]"
        initial={{ x: 60 }}
        animate={{ x: 0 }}
        exit={{ x: 60 }}
        transition={{ type: "spring", stiffness: 380, damping: 36 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between py-3">
          <h2 className="text-2xl font-bold">{t.settings}</h2>
          <button aria-label={t.close} className="rounded-full bg-high p-3 hover:text-primary" onClick={onClose}>
            <Icon d={icons.close} />
          </button>
        </div>

        <div className="space-y-3 pb-4 text-sm">
          <div className={section}>
            <p className={heading}>{t.downloadFolder}</p>
            <p className="break-all font-medium">{shownDir}</p>
            {!desktop && (
              <div className="mt-3 flex flex-wrap gap-2">
                {presets.map((p) => {
                  const selected = info.download_dir === ANDROID_ROOT + p;
                  return (
                    <button
                      key={p}
                      aria-pressed={selected}
                      onClick={() => saveFolder(ANDROID_ROOT + p)}
                      className={`min-h-9 rounded-full px-3 text-xs font-semibold ${selected ? "bg-primary text-on-primary" : "border border-line text-fg"}`}
                    >
                      {p}
                    </button>
                  );
                })}
              </div>
            )}
            <div className="mt-3 flex flex-wrap gap-2">
              <Button variant="tonal" onClick={chooseFolder}>
                <Icon d={icons.folder} className="h-4 w-4" /> {desktop ? t.change : t.otherFolder}
              </Button>
              {info.custom_download_dir && (
                <Button variant="text" onClick={() => saveFolder(null)}>
                  {t.reset}
                </Button>
              )}
            </div>
          </div>

          <div className={section}>
            <p className={heading}>{t.appearance}</p>
            <Segmented
              value={look.mode}
              onChange={look.setMode}
              options={[
                { id: "dark", label: t.themeDark },
                { id: "light", label: t.themeLight },
                { id: "system", label: t.themeSystem },
              ]}
            />
            <p className="mb-2 mt-4 font-medium">{t.accent}</p>
            <div className="flex justify-between">
              {accents.map((a) => (
                <motion.button
                  key={a.id}
                  whileTap={{ scale: 0.88 }}
                  aria-label={a.id}
                  aria-pressed={look.accent === a.id}
                  onClick={() => look.setAccent(a.id)}
                  style={{ background: a.color }}
                  className={`flex h-11 w-11 items-center justify-center text-black transition-[border-radius] ${look.accent === a.id ? "rounded-2xl ring-2 ring-fg ring-offset-2 ring-offset-high" : "rounded-full"}`}
                >
                  {look.accent === a.id && <Icon d={icons.check} />}
                </motion.button>
              ))}
            </div>
          </div>

          <div className={section}>
            <p className={heading}>{t.language}</p>
            <Segmented
              value={lang ?? "system"}
              onChange={(v) => onLanguage(v === "system" ? null : v)}
              options={[
                { id: "system", label: t.themeSystem },
                { id: "de", label: "Deutsch" },
                { id: "en", label: "English" },
              ]}
            />
          </div>

          {desktop && autostart !== null && (
            <div className={`${section} flex items-center justify-between gap-4`}>
              <span>
                <span className="block font-semibold">{t.autostart}</span>
                <span className="text-xs text-muted">{t.autostartHint}</span>
              </span>
              <Switch on={autostart} onToggle={toggleAutostart} />
            </div>
          )}

          {overview && desktop && (
            <div className={section}>
              <p className="font-semibold">{overview.relay_hosted ? t.relayOwn : t.relayPublic}</p>
              <p className="text-xs text-muted">{overview.relay_hosted ? t.relayOwnHint : t.relayPublicHint}</p>
              {overview.relay_url && <p className="mt-1 break-all font-mono text-xs text-muted">{overview.relay_url}</p>}
            </div>
          )}

          <p className="px-4 text-xs text-muted">
            {t.device}: {info.device.name} · {t.version} {info.version}
          </p>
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
  look,
  onLanguage,
  onInfo,
}: {
  info: AppInfo;
  lang: string | null;
  look: Appearance;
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
  const field = "w-full rounded-[20px] bg-high p-4 text-sm placeholder:text-muted";

  // ----- Teile der Ansicht -----

  const pairingCard = desktop ? (
    <Card key="qr" className="text-center">
      <h2 className="text-2xl font-bold">{t.scanTitle}</h2>
      <p className="mt-1 text-sm text-muted">{t.scanHint}</p>
      <div className="mx-auto mt-5 w-full max-w-[280px]">
        {overview?.qr_svg ? (
          <motion.div
            initial={{ scale: 0.9, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            className="qr rounded-[28px] bg-white p-3 ring-4 ring-primary"
            dangerouslySetInnerHTML={{ __html: overview.qr_svg }}
          />
        ) : (
          <div className="flex aspect-square items-center justify-center rounded-[28px] bg-high text-sm text-muted">{startError ? t.startFailed : t.starting}</div>
        )}
      </div>
      {overview && (
        <div className="mt-5 flex flex-wrap items-center justify-center gap-2">
          <span
            className={`inline-flex min-h-11 items-center gap-2 rounded-full bg-high px-4 text-xs font-semibold ${overview.relay_hosted ? "text-good" : "text-danger"}`}
            title={overview.relay_hosted ? t.relayOwnHint : t.relayPublicHint}
          >
            <span className="h-2 w-2 rounded-full bg-current" />
            {overview.relay_hosted ? t.relayOwn : t.relayPublic}
          </span>
          {overview.ticket && (
            <Button
              variant="text"
              onClick={async () => {
                await writeText(overview.ticket!);
                toast(t.copied);
              }}
            >
              <Icon d={icons.clipboard} className="h-4 w-4" /> {t.copyCode}
            </Button>
          )}
        </div>
      )}
      {startError && <p className="mt-3 text-xs text-danger">{startError}</p>}
    </Card>
  ) : (
    <Card key="scan" className="text-center">
      <div className="mx-auto mb-4 flex h-20 w-20 items-center justify-center rounded-[28px] bg-container text-on-container">
        <Icon d={icons.pc} className="h-10 w-10" />
      </div>
      <h2 className="text-2xl font-bold">{t.guestTitle}</h2>
      <p className="mt-1 text-sm text-muted">{t.guestHint}</p>
      <div className="mt-6 flex flex-col gap-2">
        <Button onClick={scan} disabled={pairing} className="min-h-16 text-base">
          <Icon d={icons.scan} className="h-6 w-6" /> {pairing ? t.connecting : t.scan}
        </Button>
        <Button variant="text" onClick={() => setShowPaste((v) => !v)}>
          {t.pasteCode}
        </Button>
        <AnimatePresence>
          {showPaste && (
            <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: "auto", opacity: 1 }} exit={{ height: 0, opacity: 0 }} className="flex flex-col gap-2 overflow-hidden">
              <textarea value={pasteTicket} onChange={(e) => setPasteTicket(e.target.value)} placeholder={t.pastePlaceholder} rows={3} className={`${field} font-mono text-xs`} />
              <Button variant="tonal" disabled={!pasteTicket.trim() || pairing} onClick={() => doPair(pasteTicket)}>
                {pairing ? t.connecting : t.connect}
              </Button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
      {(pending.length > 0 || pendingTexts.length > 0) && (
        <div className="mt-4 rounded-[20px] bg-container p-4 text-left text-sm text-on-container">
          <p className="font-semibold">
            {t.pendingShared}: {pending.length + pendingTexts.length}
          </p>
          <p className="text-xs opacity-80">{t.pendingSharedHint}</p>
        </div>
      )}
    </Card>
  );

  const connectedCard = (
    <Card key="connected">
      <div className="flex items-center gap-3">
        <div className="relative flex h-14 w-14 shrink-0 items-center justify-center rounded-[20px] bg-primary text-on-primary">
          <Icon d={session.peer?.platform === "android" ? icons.phone : icons.pc} className="h-7 w-7" />
          <span className={`absolute -bottom-1 -right-1 h-4 w-4 rounded-full ring-4 ring-surface ${session.reconnecting ? "animate-pulse bg-danger" : "bg-good"}`} />
        </div>
        <div className="min-w-0 flex-1">
          <p className="text-xs text-muted">{session.reconnecting ? t.reconnecting : t.connectedWith}</p>
          <p className="truncate text-lg font-bold">{session.peer?.name}</p>
          {session.path && (
            <p className={`text-xs font-semibold ${session.path === "direct" ? "text-good" : "text-primary"}`} title={session.path === "direct" ? t.pathDirectHint : t.pathRelayHint}>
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
          className={`mt-5 flex flex-col items-center justify-center rounded-[24px] border-2 border-dashed px-4 py-9 text-center transition ${
            dragging ? "border-primary bg-container text-on-container" : "border-line text-muted"
          }`}
        >
          <Icon d={icons.up} className="h-8 w-8" />
          <p className="mt-2 text-sm">{dragging ? t.dropActive : t.dropHere}</p>
        </motion.div>
      )}

      <div className={`mt-4 grid gap-2.5 ${desktop ? "grid-cols-3" : "grid-cols-2"}`}>
        <Tile primary icon={icons.file} label={t.sendFiles} onClick={() => pickFiles(false)} />
        {desktop && <Tile icon={icons.folder} label={t.sendFolder} onClick={() => pickFiles(true)} />}
        <Tile icon={icons.text} label={t.sendText} onClick={() => setShowText((v) => !v)} />
      </div>

      <AnimatePresence>
        {showText && (
          <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: "auto", opacity: 1 }} exit={{ height: 0, opacity: 0 }} className="overflow-hidden">
            <textarea autoFocus value={textDraft} onChange={(e) => setTextDraft(e.target.value)} placeholder={t.textPlaceholder} rows={3} className={`mt-4 ${field}`} />
            <div className="mt-2 flex flex-wrap justify-between gap-2">
              <Button variant="text" onClick={sendClipboard}>
                <Icon d={icons.clipboard} className="h-4 w-4" /> {t.sendClipboard}
              </Button>
              <Button disabled={!textDraft.trim()} onClick={() => sendText(textDraft)}>
                {t.send}
              </Button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      <p className="mt-4 text-center text-xs text-muted">{t.sessionHint}</p>
    </Card>
  );

  const textsCard = texts.length > 0 && (
    <Card key="texts">
      <h3 className="mb-3 text-lg font-bold">{t.receivedTexts}</h3>
      <ul className="space-y-2">
        {texts.map((x) => (
          <li key={x.id} className="rounded-[20px] bg-high p-4 text-sm">
            <p className="whitespace-pre-wrap break-words">{x.text}</p>
            <div className="mt-1.5 flex items-center justify-between text-xs text-muted">
              <span>
                {x.from} · {x.at.toLocaleTimeString()}
              </span>
              <button
                className="font-semibold text-primary"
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
        <h3 className="text-lg font-bold">{t.transfers}</h3>
        {finished && (
          <button
            className="text-xs font-semibold text-primary"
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
        <p className="py-8 text-center text-sm text-muted">{t.noTransfers}</p>
      ) : (
        <ul className="space-y-2">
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
        <p className="relative z-10 text-center text-2xl font-bold">{t.guestTitle}</p>
        <div className="relative z-0 aspect-square w-[min(72vw,60vh)] rounded-[36px] border-4 border-primary shadow-[0_0_0_200vmax_rgba(0,0,0,0.94)]">
          <motion.div
            className="absolute inset-x-5 h-1 rounded-full bg-primary"
            initial={{ top: "8%" }}
            animate={{ top: ["8%", "91%", "8%"] }}
            transition={{ duration: 2.4, repeat: Infinity, ease: "easeInOut" }}
          />
        </div>
        <p className="relative z-10 text-center text-sm text-neutral-300">{t.guestHint}</p>
        <Button variant="tonal" onClick={cancelScan} className="relative z-10">
          {t.close}
        </Button>
      </div>
    );
  }

  return (
    <div className="min-h-full">
      <div className="safe-top safe-bottom mx-auto flex min-h-full max-w-5xl flex-col px-3 sm:px-6">
        <header className="flex items-center justify-between px-1 py-3">
          <div className="flex items-center gap-3">
            <Mark />
            <div>
              <h1 className="text-2xl font-bold leading-tight tracking-tight">BeamLink</h1>
              <p className="text-xs text-muted">{t.tagline}</p>
            </div>
          </div>
          <motion.button whileTap={{ scale: 0.9 }} aria-label={t.settings} className="rounded-full bg-surface p-3 hover:text-primary" onClick={() => setShowSettings(true)}>
            <Icon d={icons.settings} />
          </motion.button>
        </header>

        <div className={`mt-2 grid flex-1 grid-cols-1 content-start gap-3 ${desktop ? "md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]" : ""}`}>
          <div className="space-y-3">
            <AnimatePresence mode="popLayout">{session.connected ? connectedCard : pairingCard}</AnimatePresence>
            {!desktop && textsCard}
          </div>
          <div className="space-y-3">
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
              role="status"
              initial={{ opacity: 0, y: 16, scale: 0.94 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 8 }}
              className={`pointer-events-auto w-full max-w-md rounded-2xl px-5 py-3.5 text-sm font-medium shadow-lg shadow-black/50 ${x.tone === "error" ? "bg-danger text-white" : "bg-fg text-bg"}`}
            >
              {x.text}
            </motion.div>
          ))}
        </AnimatePresence>
      </div>

      <AnimatePresence>
        {showSettings && (
          <SettingsPanel info={info} overview={overview} lang={lang} look={look} onClose={() => setShowSettings(false)} onLanguage={onLanguage} onInfo={onInfo} toast={toast} />
        )}
      </AnimatePresence>
    </div>
  );
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [lang, setLang] = useState<string | null>(null);
  const look = useAppearance();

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
    <MotionConfig reducedMotion="user">
      <I18nContext.Provider value={dictionaries[effective]}>
        {info && (
          <Main
            info={info}
            lang={lang}
            look={look}
            onLanguage={(l) => {
              setLang(l);
              api.setLanguage(l);
            }}
            onInfo={loadInfo}
          />
        )}
      </I18nContext.Provider>
    </MotionConfig>
  );
}
