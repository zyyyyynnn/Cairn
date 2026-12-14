// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.
import type { Tokens } from "nsh";
import { token } from "nsh";

import type { ColorExpr, Mode, ModeOrFlat, ToneColorKey } from "../schema";
import { activeSpec, cache, isDark, readMode } from "./state";

function tokenGetters<K extends string>(
  names: Record<K, keyof Tokens>,
  fallbacks: Partial<Record<K, K>> = {},
): Record<K, string> {
  const out = {} as Record<K, string>;
  for (const key of Object.keys(names) as K[]) {
    Object.defineProperty(out, key, {
      enumerable: true,
      get: () => {
        const value = readToken(names[key]);
        const fallback = fallbacks[key];
        return (
          value === undefined && fallback !== undefined ? readToken(names[fallback]) : value
        ) as string;
      },
    });
  }
  return out;
}

export interface Palette {
  background: string;
  card: string;
  cardForeground: string;
  popover: string;
  popoverForeground: string;
  muted: string;
  foreground: string;
  mutedForeground: string;
  primary: string;
  primaryForeground: string;
  secondary: string;
  secondaryForeground: string;
  accent: string;
  accentForeground: string;
  border: string;
  line: string;
  input: string;
  ring: string;
  info: string;
  infoForeground: string;
  success: string;
  successForeground: string;
  warning: string;
  warningForeground: string;
  destructive: string;
  destructiveForeground: string;
  scrim: string;
  media: string;
  onMedia: string;
}

type ColorRole = keyof Palette;

const COLOR_TOKENS = {
  background: "background",
  card: "card",
  cardForeground: "card-foreground",
  popover: "popover",
  popoverForeground: "popover-foreground",
  muted: "muted",
  foreground: "foreground",
  mutedForeground: "muted-foreground",
  primary: "primary",
  primaryForeground: "primary-foreground",
  secondary: "secondary",
  secondaryForeground: "secondary-foreground",
  accent: "accent",
  accentForeground: "accent-foreground",
  border: "border",
  line: "line",
  input: "input",
  ring: "ring",
  info: "info",
  infoForeground: "info-foreground",
  success: "success",
  successForeground: "success-foreground",
  warning: "warning",
  warningForeground: "warning-foreground",
  destructive: "destructive",
  destructiveForeground: "destructive-foreground",
  scrim: "scrim",
  media: "media",
  onMedia: "on-media",
} as unknown as Record<ColorRole, keyof Tokens>;

const INK_FALLBACKS: Partial<Record<ColorRole, ColorRole>> = {
  cardForeground: "foreground",
  popoverForeground: "foreground",
  secondaryForeground: "foreground",
  accentForeground: "foreground",
  infoForeground: "foreground",
  successForeground: "foreground",
  warningForeground: "foreground",
  destructiveForeground: "foreground",
};

export const colors: Palette = tokenGetters(COLOR_TOKENS, INK_FALLBACKS);

export function readToken(name: string): unknown {
  const m = cache();
  if (!m.tokens.has(name)) m.tokens.set(name, token(name as keyof Tokens));
  return m.tokens.get(name);
}

export function alpha(color: string, a: number): string {
  return `color-mix(in srgb, ${color} ${Math.min(Math.max(a, 0), 1) * 100}%, transparent)`;
}

const relativeAlpha = /oklch\(from \{([a-z0-9-]+)\} l c h \/ ([\d.]+)\)/g;

export function resolveTokenAliases(value: string): string {
  const m = cache();
  const cached = m.aliases.get(value);
  if (cached !== undefined) return cached;
  const out = aliases(value);
  m.aliases.set(value, out);
  return out;
}

function aliases(value: string): string {
  return value
    .replace(relativeAlpha, (whole, name: string, a: string) => {
      const c = readToken(name);
      return typeof c === "string" ? alpha(c, Number(a)) : whole;
    })
    .replace(/var\(--([a-z0-9-]+)\)/g, (whole, name: string) => {
      const c = readToken(name);
      return typeof c === "string" ? c : whole;
    })
    .replace(/\{([a-z0-9-]+)\}/g, (whole, name: string) => {
      const c = readToken(name);
      return typeof c === "string" ? c : whole;
    });
}

function resolveTintValue(role: "primary" | ToneColorKey, customAlpha?: number): string {
  const m = cache();
  const key = `${role}:${customAlpha ?? ""}`;
  const cached = m.tints.get(key);
  if (cached !== undefined) return cached;
  const out = resolveTintValue0(role, customAlpha);
  m.tints.set(key, out);
  return out;
}

function resolveTintValue0(role: "primary" | ToneColorKey, customAlpha?: number): string {
  const spec = activeSpec();
  const mode: Mode = isDark() ? "dark" : "light";
  if (customAlpha === undefined) {
    const custom = spec.tokens.tints?.[mode]?.[role];
    if (custom) return resolveTokenAliases(custom);
  }
  const base = colors[role];
  return alpha(base, customAlpha ?? spec.tokens.tintAlpha[mode]);
}

export const tints: Record<"primary" | ToneColorKey, string> = {
  get primary() {
    return resolveTintValue("primary");
  },
  get info() {
    return resolveTintValue("info");
  },
  get success() {
    return resolveTintValue("success");
  },
  get warning() {
    return resolveTintValue("warning");
  },
  get destructive() {
    return resolveTintValue("destructive");
  },
};

const PAIRED_INK = {
  secondary: "secondaryForeground",
  accent: "accentForeground",
  info: "infoForeground",
  success: "successForeground",
  warning: "warningForeground",
  destructive: "destructiveForeground",
} as const satisfies Record<"secondary" | "accent" | ToneColorKey, ColorRole>;

export function pairedInk(
  fill: string | null | undefined,
  role: "secondary" | "accent" | ToneColorKey,
): string | undefined {
  if (fill === null || fill === undefined) return undefined;
  if (resolveColor(fill) !== resolveColor(colors[role])) return undefined;
  return colors[PAIRED_INK[role]];
}

const THEME_COLOR_TOKENS = new Set<string>([
  "background",
  "card",
  "card-foreground",
  "popover",
  "popover-foreground",
  "muted",
  "foreground",
  "muted-foreground",
  "primary",
  "primary-foreground",
  "secondary",
  "secondary-foreground",
  "accent",
  "accent-foreground",
  "border",
  "line",
  "input",
  "ring",
  "info",
  "info-foreground",
  "success",
  "success-foreground",
  "warning",
  "warning-foreground",
  "destructive",
  "destructive-foreground",
  "scrim",
  "media",
  "on-media",
]);

export function resolveColor(
  expr: ModeOrFlat<ColorExpr | "none" | null> | undefined,
): string | null {
  if (expr === undefined || expr === null) return null;
  const m = cache();
  const key = colorKey(expr);
  if (m.colors.has(key)) return m.colors.get(key)!;
  const out = resolveColor0(expr);
  m.colors.set(key, out);
  return out;
}

function colorKey(expr: ModeOrFlat<ColorExpr | "none" | null>): string {
  if (expr === null) return "null";
  if (typeof expr === "string") return `s:${expr}`;
  if ("light" in expr && "dark" in expr) return `m:${colorKey(expr.light)}|${colorKey(expr.dark)}`;
  if ("tint" in expr) return `t:${expr.tint}:${expr.alpha ?? ""}`;
  return `c:${expr.color}:${expr.alpha ?? ""}`;
}

function resolveColor0(expr: ModeOrFlat<ColorExpr | "none" | null> | undefined): string | null {
  if (expr === undefined || expr === null) return null;
  const unwrapped = readMode(expr);
  if (unwrapped === null || unwrapped === "none") return null;
  if (typeof unwrapped === "string") {
    if (THEME_COLOR_TOKENS.has(unwrapped)) return readToken(unwrapped) as string;
    return resolveTokenAliases(unwrapped);
  }
  if ("tint" in unwrapped) {
    return resolveTintValue(unwrapped.tint, unwrapped.alpha);
  }
  if ("color" in unwrapped) {
    const base = THEME_COLOR_TOKENS.has(unwrapped.color)
      ? (readToken(unwrapped.color) as string)
      : resolveTokenAliases(unwrapped.color);
    return unwrapped.alpha === undefined ? base : alpha(base, unwrapped.alpha);
  }
  return null;
}
