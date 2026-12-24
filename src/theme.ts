import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { android } from "./api";

export const accents = [
  { id: "blue", color: "#2f7bff" },
  { id: "cyan", color: "#00d5ff" },
  { id: "mint", color: "#00f08a" },
  { id: "red", color: "#ff2d55" },
  { id: "orange", color: "#ff6a00" },
] as const;

export type Accent = (typeof accents)[number]["id"];
export type ThemeMode = "dark" | "light" | "system";

export function useAppearance() {
  const [mode, setMode] = useState<ThemeMode>(() => (localStorage.getItem("beamlink.theme") as ThemeMode) || "dark");
  const [accent, setAccent] = useState<Accent>(() => (localStorage.getItem("beamlink.accent") as Accent) || "blue");

  useEffect(() => {
    localStorage.setItem("beamlink.accent", accent);
    document.documentElement.dataset.accent = accent;
  }, [accent]);

  useEffect(() => {
    localStorage.setItem("beamlink.theme", mode);
    const system = window.matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      const light = mode === "light" || (mode === "system" && system.matches);
      document.documentElement.dataset.theme = light ? "light" : "dark";
      // Titelleiste (Windows) und Symbole der Statusleiste (Android) passend färben.
      if (android.available()) android.setDarkBars(!light);
      else getCurrentWindow().setTheme(light ? "light" : "dark").catch(() => {});
    };
    apply();
    system.addEventListener("change", apply);
    return () => system.removeEventListener("change", apply);
  }, [mode]);

  return { mode, setMode, accent, setAccent };
}
