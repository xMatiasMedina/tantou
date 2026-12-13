// The window's glass. Windows draws acrylic behind the page; the page shades it
// and tints it with the user's Start-menu accent (see src-tauri/src/glass.rs,
// which also matches the title bar to it).

export interface GlassColors {
  /** Black laid over the backdrop, as a CSS colour. */
  shade: string;
  /** The accent tint over the shade, as a CSS colour; null keeps the glass neutral. */
  tint: string | null;
}

declare global {
  interface Window {
    /** Set by the app before the page loads, so the first frame already has its tint. */
    __TANTOU_GLASS__?: GlassColors;
  }
}

export function applyGlass(glass: GlassColors | null | undefined): void {
  if (!glass) return;
  const root = document.documentElement.style;
  root.setProperty("--window-shade", glass.shade);
  root.setProperty("--window-tint", glass.tint ?? "transparent");
  root.setProperty("--logo-hue", `${logoRotation(glass.tint)}deg`);
}

/** The logo's own red, measured on assets/logo.webp (median hue of its coloured pixels). */
const LOGO_HUE = 3;

/**
 * How far to turn the logo's hue so it takes the accent's colour at full strength.
 * A greyish accent (no clear hue) leaves the logo red.
 */
function logoRotation(tint: string | null): number {
  const m = tint?.match(/rgb\((\d+)\s+(\d+)\s+(\d+)/);
  if (!m) return 0;
  const [r, g, b] = m.slice(1, 4).map((v) => Number(v) / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const chroma = max - min;
  if (max === 0 || chroma / max < 0.2) return 0;
  let hue = max === r ? ((g - b) / chroma) % 6 : max === g ? (b - r) / chroma + 2 : (r - g) / chroma + 4;
  hue = (hue * 60 + 360) % 360;
  const turn = (((hue - LOGO_HUE) % 360) + 540) % 360 - 180;
  return Math.round(turn);
}
