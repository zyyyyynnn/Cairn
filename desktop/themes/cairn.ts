import { defineTheme } from "../lib/ui/schema";
import winui from "./winui";

const hover = { color: "foreground", alpha: 0.06 } as const;
const floating = { background: "popover", material: null } as const;
const pressedTint = 0.11;
const raisedHover = {
  background: { color: "foreground", alpha: pressedTint },
  border: null, borderTop: null, borderBottom: null,
} as const;
const raisedPress = { ...raisedHover, background: { color: "foreground", alpha: 0.16 } } as const;
const primary = { background: "primary", border: null, borderBottom: null } as const;

const cairn = defineTheme({
  id: "cairn",
  label: "Cairn",
  accent: "theme",
  extends: winui.spec,
  tokens: {
    radius: { curve: "circular" },
    tints: {
      light: { destructive: "#fbecea" },
      dark: { destructive: "#463032" },
    },
  },
  surfaces: {
    overlay: { material: null, light: floating, dark: floating },
    modal: { material: null, light: floating, dark: floating },
    hint: { material: null, light: floating, dark: floating },
    primary: { light: primary, dark: primary },
  },
  feedback: {
    hover: { fill: hover, surface: { light: raisedHover, dark: raisedHover } },
    press: {
      tint: pressedTint,
      surface: { foreground: "foreground", light: raisedPress, dark: raisedPress },
      primary: { background: "primary", foreground: "primary-foreground", opacity: 0.85 },
    },
    focus: { style: "underline", width: 1 },
  },
  controls: {
    button: { secondary: { face: hover, edge: "none" }, shade: "none" },
    list: { item: { hover, highlight: "accent" } },
  },
  motion: {
    fast: { duration: 150, easing: "decelerate" },
    base: { duration: 180, easing: "decelerate" },
    slow: { duration: 200, easing: "decelerate" },
    presets: {
      dialogEnter: { fromScale: 1, fromY: 0, fromBlur: 0, timing: "base", spring: false },
      popoverEnter: { fromScale: 1, fromY: 0, fromBlur: 0, timing: "fast", spring: false },
    },
  },
});

export default cairn;
