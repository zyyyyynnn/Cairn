import { defineTheme } from "../lib/ui/schema";
import { base } from "../lib/ui/base";

const controlFill = { light: "oklch(1 0 0 / 0.702)", dark: "oklch(1 0 0 / 0.059)" } as const;
const subtleFill = {
  light: "oklch(0 0 0 / 0.035)",
  dark: "oklch(1 0 0 / 0.059)",
} as const;

export const winui = defineTheme({
  extends: base,
  metrics: {
    height: {
      pointer: { md: 32, lg: 40 },
    },
    density: { pointer: { gap: 8 }, touch: { pad: 16 } },
    item: { pointer: { pad: 11 }, touch: { pad: 12 } },
    control: { pointer: { padding: 6 }, touch: { gap: 12 } },
    typography: {
      label: { fontWeight: 400 },
    },
  },
  elevation: {
    light: {
      sm: null,
      md: "0 0 2px oklch(0 0 0 / 0.12), 0 4px 8px oklch(0 0 0 / 0.14)",
      lg: "0 0 8px oklch(0 0 0 / 0.12), 0 16px 32px oklch(0 0 0 / 0.14)",
      xl: "0 0 8px oklch(0 0 0 / 0.12), 0 64px 128px oklch(0 0 0 / 0.14)",
      inset: null,
      edgeSurface: null,
      edgeAccent: null,
    },
    dark: {
      sm: null,
      md: "0 0 2px oklch(0 0 0 / 0.24), 0 4px 8px oklch(0 0 0 / 0.28)",
      lg: "0 0 8px oklch(0 0 0 / 0.4), 0 16px 32px oklch(0 0 0 / 0.48)",
      xl: "0 0 8px oklch(0 0 0 / 0.4), 0 64px 128px oklch(0 0 0 / 0.48)",
      inset: null,
      edgeSurface: null,
      edgeAccent: null,
    },
  },
  surfaces: {
    card: {
      shadow: null,
      light: { border: "oklch(0 0 0 / 0.059)" },
      dark: { border: "oklch(0 0 0 / 0.102)" },
    },
    inset: {
      shadow: null,
      light: {
        background: "oklch(0.94611 0 0)",
        border: "oklch(0 0 0 / 0.059)",
        borderBottom: "oklch(0 0 0 / 0.447)",
      },
      dark: {
        background: "oklch(0.23075 0 0)",
        border: "oklch(1 0 0 / 0.071)",
        borderBottom: "oklch(1 0 0 / 0.545)",
      },
    },
    raised: {
      shadow: null,
      light: {
        border: "oklch(0 0 0 / 0.059)",
        borderBottom: "oklch(0 0 0 / 0.161)",
      },
      dark: {
        border: "oklch(1 0 0 / 0.071)",
        borderTop: "oklch(1 0 0 / 0.094)",
      },
    },
    overlay: {
      light: {
        background: { color: "popover", alpha: 0.85 },
        border: "oklch(0 0 0 / 0.059)",
      },
      dark: {
        background: { color: "popover", alpha: 0.9 },
        border: "oklch(0 0 0 / 0.2)",
      },
    },
    modal: {
      border: "oklch(0.5624 0 0 / 0.4)",
      light: {
        background: { color: "background", alpha: 0.94 },
      },
      dark: {
        background: { color: "background", alpha: 0.94 },
      },
    },
    hint: {
      border: "line",
      shadow: "md",
      light: {
        background: { color: "popover", alpha: 0.88 },
      },
      dark: {
        background: { color: "popover", alpha: 0.92 },
      },
    },
    primary: {
      shadow: null,
      light: {
        border: "oklch(0.52768 0.14982 252.341)",
        borderBottom: "oklch(0.34485 0.10621 252.962)",
      },
      dark: {
        border: "oklch(0.81732 0.11439 230)",
        borderBottom: "oklch(0.7208 0.10826 230.667)",
      },
    },
  },
  feedback: {
    hover: {
      fill: { light: "oklch(0.97315 0 0)", dark: "oklch(0.31714 0 0)" },
      surface: {
        shadow: null,
        light: {
          background: "oklch(0.98211 0 0 / 0.502)",
          border: "oklch(0 0 0 / 0.059)",
          borderBottom: "oklch(0 0 0 / 0.161)",
        },
        dark: {
          background: "oklch(1 0 0 / 0.082)",
          border: "oklch(1 0 0 / 0.071)",
          borderTop: "oklch(1 0 0 / 0.094)",
        },
      },
    },
    press: {
      scale: 1,
      surface: {
        foreground: "muted-foreground",
        shadow: null,
        light: {
          background: "oklch(0.98211 0 0 / 0.302)",
          border: "oklch(0 0 0 / 0.059)",
        },
        dark: {
          background: "oklch(1 0 0 / 0.031)",
          border: "oklch(1 0 0 / 0.071)",
        },
      },
      primary: {
        opacity: 1,
        background: {
          light: "oklch(0.5773 0.13223 250.006)",
          dark: "oklch(0.70029 0.10192 230.522)",
        },
        foreground: {
          light: "oklch(0.87245 0.03754 247.003)",
          dark: "oklch(0.42706 0.05878 229.834)",
        },
      },
    },
    focus: {
      style: "double",
      width: 2,
      innerColor: { light: "oklch(1 0 0)", dark: "oklch(0.14479 0 0)" },
    },
    disabled: {
      contentOpacity: 0.36,
      replaceFace: true,
      surface: {
        shadow: null,
        light: {
          background: "oklch(0.97015 0 0)",
          foreground: "oklch(0.68949 0 0)",
          border: "oklch(0 0 0 / 0.059)",
        },
        dark: {
          background: "oklch(0.28502 0 0)",
          foreground: "oklch(0.54863 0 0)",
          border: "oklch(1 0 0 / 0.071)",
        },
      },
    },
    passive: { pressedOpacity: 1 },
  },
  motion: {
    state: { duration: 83, easing: "decelerate" },
    fast: { duration: 167, easing: "point-to-point" },
    default: { duration: 250, easing: "decelerate" },
    slow: { duration: 333, easing: "decelerate" },
    spring: { stiffness: 500, damping: 46 },
    springs: {
      snappy: { stiffness: 650, damping: 52 },
      smooth: { stiffness: 420, damping: 42 },
      bouncy: { stiffness: 360, damping: 40 },
    },
    presets: {
      popoverEnter: { fromScale: 0.98, fromY: -6, spring: "smooth" },
      dialogEnter: { fromScale: 1.05, spring: "bouncy" },
      indicatorGlide: { spring: "snappy" },
      reveal: { spring: "smooth" },
    },
  },
  controls: {
    button: {
      secondary: { face: controlFill, edge: { surface: "raised" } },
      outline: { face: controlFill, edge: { surface: "raised" } },
      destructive: { edge: "none" },
    },
    spinner: { trackOpacity: 0 },
    list: { item: { highlight: subtleFill, hover: subtleFill, edge: "none" } },
    tabs: {
      track: {
        edge: { color: "line" },
        corner: "control",
      },
      indicator: {
        shadow: null,
        light: { border: "transparent" },
        dark: { background: "card", border: "transparent" },
      },
    },
  },
});

export default winui;
