// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import {
  contrastRatio,
  luminance,
  oklchColor,
  parseColor,
  readableForeground,
  rgbToOklch,
} from "./relative-color";
import type { AccentSource, AppTheme, CorePalette, Mode, ThemeSpec, TokensSpec } from "./schema";
import { compileNshTheme } from "./schema";

const TEXT_CONTRAST = 4.5;

const LABEL_CONTRAST = 3;

const SYSTEM_LABEL = "oklch(1 0 0)";

const RING_CONTRAST = 3;

export function chooseSystemAccent(
  accent: AccentSource | undefined,
  systemColor: string | null,
): string | null {
  if (accent !== "system" || typeof systemColor !== "string") return null;
  const value = systemColor.trim();
  if (value.length === 0) return null;
  try {
    parseColor(value);
  } catch {
    return null;
  }
  return value;
}

function backgrounds(palette: CorePalette): string[] {
  const values = [
    palette.background,
    palette.card,
    palette.popover,
    palette.muted,
    palette.secondary,
    palette.accent,
  ];
  return values.filter((value) => {
    try {
      parseColor(value);
      return true;
    } catch {
      return false;
    }
  });
}

function meets(color: string, surfaces: readonly string[], minimum: number): boolean {
  return surfaces.every((surface) => contrastRatio(color, surface) >= minimum);
}

export function readableAccent(
  color: string,
  surfaces: readonly string[],
  minimum: number,
): string {
  if (surfaces.length === 0 || meets(color, surfaces, minimum)) return color;
  const base = rgbToOklch(parseColor(color));
  let closest: { color: string; distance: number } | null = null;
  const steps = 200;
  for (let i = 0; i <= steps; i += 1) {
    const l = i / steps;
    const candidate = oklchColor(l, base.c, base.h);
    if (!meets(candidate, surfaces, minimum)) continue;
    const distance = Math.abs(l - base.l);
    if (closest === null || distance < closest.distance - 1e-9) {
      closest = { color: candidate, distance };
    }
  }
  if (closest !== null) return closest.color;
  const surfaceLuminance =
    surfaces.reduce((sum, surface) => sum + luminance(surface), 0) / surfaces.length;
  return surfaceLuminance >= 0.5 ? oklchColor(0, base.c, base.h) : oklchColor(1, base.c, base.h);
}

function followsPrimary(tint: string | undefined): boolean {
  return tint !== undefined && (tint.includes("{primary}") || tint.includes("var(--primary)"));
}

function accentPalette(palette: CorePalette, chosen: string): CorePalette {
  const surfaces = backgrounds(palette);
  const ink = readableAccent(chosen, surfaces, TEXT_CONTRAST);
  const ring = readableAccent(chosen, surfaces, RING_CONTRAST);
  return {
    ...palette,
    primary: chosen,
    "primary-foreground":
      contrastRatio(SYSTEM_LABEL, chosen) >= LABEL_CONTRAST
        ? SYSTEM_LABEL
        : readableForeground(chosen),
    "primary-ink": ink,
    ring,
  };
}

function accentTints(tokens: TokensSpec, chosen: string): TokensSpec["tints"] {
  const original = tokens.tints;
  const out: Partial<Record<Mode, Partial<Record<"primary", string>>>> = {};
  for (const mode of ["light", "dark"] as const) {
    const tint = original?.[mode]?.primary;
    if (followsPrimary(tint)) continue;
    const alpha = tokens.tintAlpha[mode];
    out[mode] = { primary: `color-mix(in srgb, ${chosen} ${alpha * 100}%, transparent)` };
  }
  if (out.light === undefined && out.dark === undefined) return original;
  return {
    ...original,
    ...out,
  };
}

export function applySystemAccent(spec: ThemeSpec, chosen: string): ThemeSpec {
  const tokens: TokensSpec = {
    ...spec.tokens,
    light: accentPalette(spec.tokens.light, chosen),
    dark: accentPalette(spec.tokens.dark, chosen),
    tints: accentTints(spec.tokens, chosen),
  };
  return { ...spec, tokens };
}

interface Effective {
  readonly system: string;
  readonly theme: AppTheme;
}

const effectiveThemes = new WeakMap<AppTheme, Effective>();

export function withSystemAccent(theme: AppTheme, systemColor: string | null): AppTheme {
  const chosen = chooseSystemAccent(theme.spec.accent, systemColor);
  if (chosen === null) return theme;
  const cached = effectiveThemes.get(theme);
  if (cached?.system === chosen) return cached.theme;
  const spec = applySystemAccent(theme.spec, chosen);
  const effective: AppTheme = {
    id: theme.id,
    label: theme.label,
    theme: compileNshTheme(spec),
    spec,
  };
  effectiveThemes.set(theme, { system: chosen, theme: effective });
  return effective;
}
