// The highlight colours offered on right-click: a row of presets the user can change,
// plus their own custom colour. Kept for every window in localStorage.
import { create } from "zustand";

const STORAGE_KEY = "tantou.highlightColors";

/** Classic highlighter yellow first: plain "Highlight" uses the first preset. */
export const DEFAULT_PRESETS = ["#ffe500", "#8ef07a", "#7fd3ff", "#ff8ad8", "#ffb35c"];

interface Saved {
  presets: string[];
  custom: string | null;
}

function load(): Saved {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null") as Partial<Saved> | null;
    const presets = Array.isArray(saved?.presets) && saved.presets.length === DEFAULT_PRESETS.length ? saved.presets.filter(isHex) : [];
    return {
      presets: presets.length === DEFAULT_PRESETS.length ? presets : [...DEFAULT_PRESETS],
      custom: typeof saved?.custom === "string" && isHex(saved.custom) ? saved.custom : null,
    };
  } catch {
    return { presets: [...DEFAULT_PRESETS], custom: null };
  }
}

function isHex(value: unknown): value is string {
  return typeof value === "string" && /^#[0-9a-f]{6}$/i.test(value);
}

interface HighlightColors extends Saved {
  setPreset(index: number, color: string): void;
  setCustom(color: string): void;
  resetPresets(): void;
}

export const useHighlightColors = create<HighlightColors>((set, get) => {
  const save = () => localStorage.setItem(STORAGE_KEY, JSON.stringify({ presets: get().presets, custom: get().custom }));
  return {
    ...load(),
    setPreset: (index, color) => {
      set({ presets: get().presets.map((c, i) => (i === index ? color.toLowerCase() : c)) });
      save();
    },
    setCustom: (color) => {
      set({ custom: color.toLowerCase() });
      save();
    },
    resetPresets: () => {
      set({ presets: [...DEFAULT_PRESETS] });
      save();
    },
  };
});

/** The colour plain "Highlight" uses. */
export const defaultHighlightColor = () => useHighlightColors.getState().presets[0] ?? DEFAULT_PRESETS[0];
