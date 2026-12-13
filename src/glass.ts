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
}
