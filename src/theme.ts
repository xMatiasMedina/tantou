// Tantou's Fluent 2 theme for a glass window (Windows 11 dark acrylic): controls
// are translucent fills on the glass, as in WinUI, floating surfaces get the
// flyout glass from styles.css, and every highlight is the user's own Windows
// accent colour.
import { createDarkTheme, type BrandVariants, type Theme } from "@fluentui/react-components";

/** Windows' default accent palette (blue), lightest to darkest, used outside Windows or when unreadable. */
export const DEFAULT_ACCENT_PALETTE = ["#99ebff", "#4cc2ff", "#0091f8", "#0078d4", "#0067c0", "#003e92", "#001a68"];

function mix(hex: string, target: number, amount: number): string {
  const n = parseInt(hex.slice(1), 16);
  const channel = (shift: number) => {
    const c = (n >> shift) & 0xff;
    return Math.round(c + (target - c) * amount);
  };
  return `#${[channel(16), channel(8), channel(0)].map((c) => c.toString(16).padStart(2, "0")).join("")}`;
}

/** A 16-step Fluent brand ramp centred on the accent colour. */
function brandRamp(accent: string): BrandVariants {
  const steps = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160] as const;
  const ramp = {} as Record<(typeof steps)[number], string>;
  steps.forEach((step, i) => {
    // 80 is the accent itself; darker below, lighter above.
    ramp[step] = i <= 7 ? mix(accent, 0, (7 - i) / 9) : mix(accent, 255, (i - 7) / 10);
  });
  return ramp as BrandVariants;
}

export function createTantouTheme(palette: string[] = DEFAULT_ACCENT_PALETTE): Theme {
  const [light3, light2, light1, accent] = palette.length >= 4 ? palette : DEFAULT_ACCENT_PALETTE;
  const base = createDarkTheme(brandRamp(accent));
  const subtleHover = "rgba(255, 255, 255, 0.06)";
  const subtlePressed = "rgba(255, 255, 255, 0.04)";
  // WinUI's dark control fills: rest, hover and pressed.
  const controlFill = "rgba(255, 255, 255, 0.06)";
  const controlHover = "rgba(255, 255, 255, 0.085)";
  const controlPressed = "rgba(255, 255, 255, 0.035)";
  return {
    ...base,
    fontFamilyBase: "'Segoe UI Variable Text', 'Segoe UI', 'Yu Gothic UI', system-ui, sans-serif",
    // Controls (buttons, fields) are translucent fills on the glass, as in Windows 11.
    // Fluent also paints its menus, dialogs and toasts with this token: styles.css
    // gives those the flyout glass instead.
    colorNeutralBackground1: controlFill,
    colorNeutralBackground1Hover: controlHover,
    colorNeutralBackground1Pressed: controlPressed,
    colorNeutralBackground1Selected: controlHover,
    colorNeutralBackground2: "rgba(0, 0, 0, 0.3)",
    colorNeutralBackground3: "rgba(255, 255, 255, 0.04)",
    colorNeutralBackgroundAlpha: "rgba(255, 255, 255, 0.04)",
    colorSubtleBackground: "transparent",
    colorSubtleBackgroundHover: subtleHover,
    colorSubtleBackgroundPressed: subtlePressed,
    colorSubtleBackgroundSelected: "rgba(255, 255, 255, 0.08)",
    colorTransparentBackgroundHover: subtleHover,
    colorTransparentBackgroundPressed: subtlePressed,
    colorNeutralBackgroundInverted: "#ffffff",
    // Text, following the Windows 11 dark text ramp.
    colorNeutralForeground1: "#ffffff",
    colorNeutralForeground2: "rgba(255, 255, 255, 0.79)",
    colorNeutralForeground3: "rgba(255, 255, 255, 0.55)",
    colorNeutralForeground4: "rgba(255, 255, 255, 0.4)",
    colorNeutralForegroundDisabled: "rgba(255, 255, 255, 0.36)",
    // Hairlines instead of slabs.
    colorNeutralStroke1: "rgba(255, 255, 255, 0.16)",
    colorNeutralStroke1Hover: "rgba(255, 255, 255, 0.24)",
    colorNeutralStroke2: "rgba(255, 255, 255, 0.09)",
    colorNeutralStroke3: "rgba(255, 255, 255, 0.06)",
    colorNeutralStrokeAccessible: "rgba(255, 255, 255, 0.55)",
    // Accent: Windows dark mode fills with the light accent and puts black text on it.
    colorBrandBackground: light2,
    colorBrandBackgroundHover: mix(light2, 255, 0.12),
    colorBrandBackgroundPressed: light1,
    colorBrandBackgroundSelected: light2,
    colorNeutralForegroundOnBrand: "#000000",
    colorBrandForeground1: light3,
    colorBrandForeground2: light2,
    colorBrandForegroundLink: light3,
    colorBrandForegroundLinkHover: mix(light3, 255, 0.2),
    colorCompoundBrandStroke: light2,
    colorCompoundBrandForeground1: light2,
    colorCompoundBrandBackground: light2,
    colorBrandStroke1: light2,
    colorStrokeFocus2: "#ffffff",
  };
}
