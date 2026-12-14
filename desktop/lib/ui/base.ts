// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.
import type { ThemeSpec } from "./schema";

export const base: ThemeSpec = {
  tokens: {
    radius: { curve: "continuous" },
    tintAlpha: { light: 0.1, dark: 0.16 },
  },
  metrics: {
    height: {
      pointer: { sm: 24, md: 28, lg: 32 },
      touch: { sm: 32, md: 40, lg: 48 },
    },
    icon: {
      pointer: { sm: 12, md: 16, lg: 20 },
      touch: { sm: 16, md: 20, lg: 24 },
    },
    density: {
      pointer: { pad: 12, gap: 12 },
      touch: { pad: 12, gap: 12 },
    },
    control: {
      pointer: { padding: 8, gap: 8 },
      touch: { padding: 8, gap: 8 },
    },
    item: {
      pointer: { inset: 4, pad: 8, bleed: 4 },
      touch: { inset: 8, pad: 8, bleed: 8 },
    },
    hit: { pointer: 0, touch: 44 },
    stroke: { hairline: 1, control: 1 },
    typography: {
      caption: { fontWeight: 400, letterSpacing: 0 },
      detail: { fontWeight: 400, letterSpacing: 0 },
      body: { fontWeight: 400, letterSpacing: 0 },
      label: { fontWeight: 500, letterSpacing: 0 },
      title: { fontWeight: 600, letterSpacing: 0 },
      headline: { fontWeight: 600, letterSpacing: 0 },
      display: { fontWeight: 600, letterSpacing: 0 },
    },
  },
  elevation: {
    light: {
      sm: "0 1px 0 oklch(0.1686 0.02256 263.693 / 0.05)",
      md: "0 1px 0 oklch(0.1686 0.02256 263.693 / 0.04)",
      lg: "0 1px 0 oklch(0.1686 0.02256 263.693 / 0.04), 0 12px 28px -10px oklch(0.1686 0.02256 263.693 / 0.22)",
      xl: "0 1px 0 oklch(0.1686 0.02256 263.693 / 0.04), 0 12px 28px -10px oklch(0.1686 0.02256 263.693 / 0.22)",
      inset: "inset 0 1px 1px oklch(0.1686 0.02256 263.693 / 0.06)",
      edgeSurface: "inset 0 1px 0 oklch(1 0 0), inset 0 2px 0 oklch(1 0 0 / 0.6)",
      edgeAccent:
        "inset 0 1px 0 oklch(1 0 0 / 0.55), inset 0 -1px 0 oklch(0.42761 0.11265 128.534 / 0.12), 0 1px 0 oklch(0.42761 0.11265 128.534 / 0.14)",
    },
    dark: {
      sm: "0 1px 1px oklch(0 0 0 / 0.12)",
      md: "0 1px 0 oklch(0 0 0 / 0.35)",
      lg: "0 1px 0 oklch(0 0 0 / 0.4), 0 16px 32px -10px oklch(0 0 0 / 0.6)",
      xl: "0 1px 0 oklch(0 0 0 / 0.4), 0 16px 32px -10px oklch(0 0 0 / 0.6)",
      inset: "inset 0 1px 1px oklch(0 0 0 / 0.2)",
      edgeSurface: "inset 0 0 0 1px oklch(1 0 0 / 0.06), inset 0 1px 1px oklch(1 0 0 / 0.08)",
      edgeAccent:
        "inset 0 0 0 1px oklch(1 0 0 / 0.22), inset 0 1px 1px oklch(1 0 0 / 0.35), 0 1px 1px oklch(0 0 0 / 0.12)",
    },
  },
  surfaces: {
    card: {
      background: "card",
      foreground: "foreground",
      border: "border",
      shadow: "md",
    },
    inset: {
      light: { background: "oklch(0.96124 0.00414 271.369)" },
      dark: { background: "oklch(0.23027 0.01247 264.293)" },
      foreground: "foreground",
      border: "border",
      shadow: "inset",
    },
    raised: {
      background: "secondary",
      foreground: "foreground",
      shadow: ["edgeSurface", "sm"],
      light: { border: "border" },
      dark: { border: "oklch(0 0 0 / 0.5)" },
    },
    overlay: {
      background: "popover",
      foreground: "foreground",
      border: "border",
      shadow: "lg",
    },
    modal: {
      background: "card",
      foreground: "foreground",
      border: "border",
      shadow: "xl",
    },
    hint: {
      background: "card",
      foreground: "foreground",
      border: "border",
      shadow: "lg",
    },
    primary: {
      background: "primary",
      foreground: "primary-foreground",
      shadow: "edgeAccent",
      light: {
        border: "color-mix(in srgb, {primary} 78%, oklch(0 0 0))",
      },
      dark: {
        border: "color-mix(in srgb, {primary} 45%, oklch(0 0 0))",
      },
    },
  },
  feedback: {
    hover: {
      overlay: 0,
      fill: { color: "foreground", alpha: 0.05 },
      faceOpacity: 0.94,
      destructiveTint: 0.16,
      grow: 1.1,
      surface: {
        foreground: "foreground",
        shadow: ["edgeSurface", "sm"],
        light: { background: "popover", border: "border" },
        dark: { background: "input", border: "oklch(0 0 0 / 0.5)" },
      },
    },
    press: {
      scale: 0.97,
      compactScale: 0.9,
      translateY: 0,
      overlay: 0,
      tint: 0.1,
      destructiveTint: 0.22,
      surface: {
        foreground: "foreground",
        shadow: "inset",
        light: { background: "muted", border: "input" },
        dark: { background: "line", border: "oklch(0 0 0 / 0.5)" },
      },
      primary: { opacity: 0.88 },
    },
    selected: {
      faceOpacity: 0.88,
      destructiveTint: 0.2,
    },
    focus: {
      style: "halo",
      width: 3,
      offset: 0,
      innerColor: "card",
    },
    disabled: {
      contentOpacity: 0.5,
      triggerOpacity: 0.35,
      replaceFace: false,
      surface: {
        background: "secondary",
        foreground: "foreground",
        shadow: ["edgeSurface", "sm"],
        light: { border: "border" },
        dark: { border: "border" },
      },
    },
    passive: {
      restOpacity: 0.5,
      pressedOpacity: 0.7,
      valueOpacity: 0.6,
    },
  },
  motion: {
    state: { duration: 120, easing: "out-cubic" },
    fast: { duration: 150, easing: "out-cubic" },
    default: { duration: 250, easing: "out-cubic" },
    slow: { duration: 350, easing: "out-cubic" },
    presets: {
      popoverEnter: { fromScale: 0.96, fromY: 0, timing: "fast" },
      dialogEnter: { fromScale: 0.96, fromY: 0, timing: "default" },
      indicatorGlide: { timing: "fast" },
    },
  },
  controls: {
    button: {
      corner: { sm: "control", md: "control", lg: "control" },
      pressed: { face: { surface: "primary" }, ink: "primary-foreground" },
      secondary: { face: { surface: "raised" }, edge: "border" },
      outline: { face: "none", edge: "border" },
      destructive: { edge: { color: "destructive", alpha: 0.32 } },
      shade: "raised",
    },
    spinner: { trackOpacity: 0.25 },
    popup: { corner: "container" },
    list: {
      item: {
        highlight: { tint: "primary" },
        hover: "accent",
        edge: { color: "primary", alpha: 0.3 },
      },
    },
    tabs: {
      track: {
        face: { surface: "inset" },
        edge: { color: "border", width: 1 },
        corner: "full",
        shade: "inset",
      },
      indicator: {
        foreground: "foreground",
        shadow: ["edgeSurface", "sm"],
        light: {
          background: "card",
          border: "border",
        },
        dark: {
          background: "secondary",
          border: "oklch(0 0 0 / 0.5)",
        },
      },
    },
  },
};
