import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Peer = { name: string; platform: string };

export type SessionView = {
  connected: boolean;
  peer: Peer | null;
  reconnecting: boolean;
  path: "direct" | "relay" | null;
};

export type TransferState = "preparing" | "waiting" | "running" | "retrying" | "done" | "failed";

export type TransferView = {
  id: number;
  direction: "send" | "receive";
  label: string;
  files: number;
  bytes: number;
  done: number;
  state: TransferState;
  error: string | null;
  saved_to: string | null;
};

export type AppInfo = {
  role: "host" | "guest";
  platform: string;
  device: Peer;
  download_dir: string;
  custom_download_dir: boolean;
  language: string | null;
  version: string;
};

export type Overview = {
  session: SessionView;
  ticket: string | null;
  qr_svg: string | null;
  relay_url: string | null;
  relay_hosted: boolean;
  transfers: TransferView[];
};

export type BeamEvent =
  | { kind: "session"; state: SessionView }
  | { kind: "transfer"; transfer: TransferView }
  | { kind: "text"; from: string; text: string }
  | { kind: "log"; line: string };

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  overview: () => invoke<Overview>("overview"),
  pair: (ticket: string) => invoke<SessionView>("pair", { ticket }),
  disconnect: () => invoke<void>("disconnect"),
  sendFiles: (paths: string[]) => invoke<number>("send_files", { paths }),
  sendText: (text: string) => invoke<void>("send_text", { text }),
  cancel: (id: number) => invoke<void>("cancel_transfer", { id }),
  clearFinished: () => invoke<void>("clear_finished"),
  setDownloadDir: (dir: string | null) => invoke<string>("set_download_dir", { dir }),
  setLanguage: (language: string | null) => invoke<void>("set_language", { language }),
};

export function onBeamEvent(cb: (e: BeamEvent) => void): Promise<UnlistenFn> {
  return listen<BeamEvent>("beamlink", (e) => cb(e.payload));
}

export function onReady(cb: () => void): Promise<UnlistenFn> {
  return listen("beamlink-ready", () => cb());
}

// ---------------------------------------------------------------------------------------
// Android-Brücke (MainActivity.kt): Dateiauswahl und Teilen-Menü liefern offene
// Dateideskriptoren mit Name und Größe.

export type SharedFile = { fd: number; size: number; name: string };

declare global {
  interface Window {
    BeamLinkAndroid?: {
      pickFiles: () => void;
      ready: () => void;
      setStatus: (connected: boolean, text: string) => void;
      pickFolder: () => void;
      setDarkBars: (dark: boolean) => void;
    };
    __beamlinkFiles?: (files: SharedFile[]) => void;
    __beamlinkText?: (text: string) => void;
    __beamlinkFolder?: (path: string | null, error: "unsupported" | "denied" | null) => void;
  }
}

export const android = {
  available: () => typeof window.BeamLinkAndroid !== "undefined",
  pickFiles: () => window.BeamLinkAndroid?.pickFiles(),
  /** Benachrichtigung aktualisieren; solange verbunden, bleibt das Gerät wach. */
  setStatus: (connected: boolean, text: string) => window.BeamLinkAndroid?.setStatus(connected, text),
  /** Meldet bereit; Kotlin schickt dann noch wartende geteilte Dateien. */
  listen(cb: (files: SharedFile[]) => void) {
    window.__beamlinkFiles = cb;
    window.BeamLinkAndroid?.ready();
  },
  /** Öffnet die Ordnerauswahl; das Ergebnis kommt über `window.__beamlinkFolder`. */
  pickFolder: () => window.BeamLinkAndroid?.pickFolder(),
  setDarkBars: (dark: boolean) => window.BeamLinkAndroid?.setDarkBars(dark),
  toPaths: (files: SharedFile[]) => files.map((f) => `fd:${f.fd}:${f.size}:${f.name}`),
};

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}
