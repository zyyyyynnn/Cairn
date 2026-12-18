// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { Tokens } from "nsh";
import { token } from "nsh";

import { oklchToHex6, replaceRelativeColors } from "../relative-color";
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
  primaryInk: string;
  secondary: string;
  secondaryForeground: string;
  accent: string;
  accentForeground: string;
  border: string;
  line: string;
  input: string;
  ring: string;
  info: string;
  success: string;
  warning: string;
  destructive: string;
  scrim: string;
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
  primaryInk: "primary-ink",
  secondary: "secondary",
  secondaryForeground: "secondary-foreground",
  accent: "accent",
  accentForeground: "accent-foreground",
  border: "border",
  line: "line",
  input: "input",
  ring: "ring",
  info: "info",
  success: "success",
  warning: "warning",
  destructive: "destructive",
  scrim: "scrim",
} as unknown as Record<ColorRole, keyof Tokens>;

const INK_FALLBACKS: Partial<Record<ColorRole, ColorRole>> = {
  primaryInk: "primary",
  cardForeground: "foreground",
  popoverForeground: "foreground",
  secondaryForeground: "foreground",
  accentForeground: "foreground",
};

const TOKEN_FALLBACKS = new Map<string, keyof Tokens>(
  Object.entries(INK_FALLBACKS).map(([role, fallback]) => [
    COLOR_TOKENS[role as ColorRole],
    COLOR_TOKENS[fallback as ColorRole],
  ]),
);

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

const UNRESOLVED_OPEN = "\uE000";
const UNRESOLVED_CLOSE = "\uE001";

function aliases(value: string): string {
  const kept: string[] = [];
  const keep = (expression: string) => {
    kept.push(expression);
    return `${UNRESOLVED_OPEN}${kept.length - 1}${UNRESOLVED_CLOSE}`;
  };
  const oldAlpha = (whole: string, name: string, a: string) => {
    const c = readToken(name);
    return typeof c === "string" ? alpha(c, Number(a)) : whole;
  };
  const oldResolved = value.replace(relativeAlpha, oldAlpha);
  const replaced = replaceRelativeColors(
    oldResolved,
    (name) => {
      const c = readToken(name);
      return typeof c === "string" ? c : undefined;
    },
    keep,
  );
  const resolved = replaced
    .replace(/var\(--([a-z0-9-]+)\)/g, (whole, name: string) => {
      const c = readToken(name);
      return typeof c === "string" ? c : whole;
    })
    .replace(/\{([a-z0-9-]+)\}/g, (whole, name: string) => {
      const c = readToken(name);
      return typeof c === "string" ? c : whole;
    });
  return resolved.replace(
    new RegExp(`${UNRESOLVED_OPEN}(\\d+)${UNRESOLVED_CLOSE}`, "g"),
    (_, i: string) => kept[Number(i)]!,
  );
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

export type Tone = "neutral" | "primary" | ToneColorKey;

const PAIRED_INK = {
  secondary: "secondaryForeground",
  accent: "accentForeground",
} as const satisfies Record<"secondary" | "accent", ColorRole>;

export function pairedInk(
  fill: string | null | undefined,
  role: "secondary" | "accent",
): string | undefined {
  if (fill === null || fill === undefined) return undefined;
  if (resolveColor(fill) !== resolveColor(colors[role])) return undefined;
  return colors[PAIRED_INK[role]];
}

export const toneColor = (tone: Tone): string =>
  tone === "neutral"
    ? colors.mutedForeground
    : tone === "primary"
      ? colors.primaryInk
      : colors[tone];

export const toneTint = (tone: Tone): string =>
  tone === "neutral"
    ? alpha(colors.mutedForeground, activeSpec().tokens.tintAlpha[isDark() ? "dark" : "light"])
    : tints[tone];

const THEME_COLOR_TOKENS = new Set<string>(Object.values(COLOR_TOKENS));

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

function readColorToken(name: string): string | null {
  const fallback = TOKEN_FALLBACKS.get(name);
  const value = readToken(name) ?? (fallback === undefined ? undefined : readToken(fallback));
  return typeof value === "string" ? value : null;
}

function resolveColor0(expr: ModeOrFlat<ColorExpr | "none" | null> | undefined): string | null {
  if (expr === undefined || expr === null) return null;
  const unwrapped = readMode(expr);
  if (unwrapped === null || unwrapped === "none") return null;
  if (typeof unwrapped === "string") {
    if (unwrapped === "primary-ink" || THEME_COLOR_TOKENS.has(unwrapped)) {
      return readColorToken(unwrapped);
    }
    return resolveTokenAliases(unwrapped);
  }
  if ("tint" in unwrapped) {
    return resolveTintValue(unwrapped.tint, unwrapped.alpha);
  }
  if ("color" in unwrapped) {
    const base =
      unwrapped.color === "primary-ink" || THEME_COLOR_TOKENS.has(unwrapped.color)
        ? readColorToken(unwrapped.color)
        : resolveTokenAliases(unwrapped.color);
    if (base === null) return null;
    return unwrapped.alpha === undefined ? base : alpha(base, unwrapped.alpha);
  }
  return null;
}

function chartAt(index: 0 | 1 | 2 | 3 | 4): string {
  const m = cache();
  const cached = m.charts.get(index);
  if (cached !== undefined) return cached;
  const value = chartAt0(index);
  m.charts.set(index, value);
  return value;
}

function chartAt0(index: 0 | 1 | 2 | 3 | 4): string {
  return [colors.primary, colors.info, colors.success, colors.warning, colors.destructive][index]!;
}

export const chart = {
  get chart1() {
    return chartAt(0);
  },
  get chart2() {
    return chartAt(1);
  },
  get chart3() {
    return chartAt(2);
  },
  get chart4() {
    return chartAt(3);
  },
  get chart5() {
    return chartAt(4);
  },
};

export function identityColor(key: string): {
  background: string;
  foreground: string;
  border: string;
} {
  const h = identityHue(key);
  return isDark()
    ? {
        background: oklchToHex6(0.3, 0.05, h),
        foreground: oklchToHex6(0.82, 0.11, h),
        border: oklchToHex6(0.36, 0.06, h),
      }
    : {
        background: oklchToHex6(0.97, 0.032, h),
        foreground: oklchToHex6(0.5, 0.145, h),
        border: oklchToHex6(0.89, 0.05, h),
      };
}

const IDENTITY_HUES = 12;

function fnv1a(text: string): number {
  let h = 2166136261;
  for (const c of text) {
    h ^= c.codePointAt(0) ?? 0;
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

function identityHue(key: string): number {
  return (fnv1a(key) % IDENTITY_HUES) * (360 / IDENTITY_HUES);
}
