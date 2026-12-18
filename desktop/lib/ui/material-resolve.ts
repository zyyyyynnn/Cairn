// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { findPreset, recipeOf } from "./materials";
import { css, parseColor, resolveColour, type Rgb } from "./relative-color";
import type {
  AppTheme,
  ColorExpr,
  MaterialRecipe,
  Mode,
  SheenSpec,
  SurfaceLayer,
  SurfaceRole,
} from "./schema";

const TEXT = 4.5;

const ROLE_INK: Partial<Record<SurfaceRole, string>> = {
  card: "card-foreground",
  overlay: "popover-foreground",
};

function varsFor(theme: AppTheme, mode: Mode): Record<string, string> {
  return { ...theme.theme.cssVars.theme, ...theme.theme.cssVars[mode] };
}

function resolveCssValue(value: string, vars: Record<string, string>): Rgb | undefined {
  const text = value.trim();
  if (/^transparent$|^none$/i.test(text)) return undefined;
  return resolveColour(text, vars);
}

function resolveExpr(
  expr: ColorExpr | null | undefined,
  theme: AppTheme,
  mode: Mode,
  vars: Record<string, string>,
): Rgb | undefined {
  if (expr === undefined || expr === null || expr === "none" || expr === "transparent") {
    return undefined;
  }
  if (typeof expr === "string") {
    if (expr in vars) return resolveCssValue(vars[expr]!, vars);
    return resolveCssValue(expr, vars);
  }
  if ("tint" in expr) {
    const custom = theme.spec.tokens.tints?.[mode]?.[expr.tint];
    if (custom) return resolveCssValue(custom, vars);
    const base = resolveCssValue(vars[expr.tint] ?? vars.primary!, vars);
    return base ? { ...base, a: expr.alpha ?? theme.spec.tokens.tintAlpha[mode] } : undefined;
  }
  if ("color" in expr) {
    const base =
      expr.color in vars
        ? resolveCssValue(vars[expr.color]!, vars)
        : resolveCssValue(expr.color, vars);
    return base ? { ...base, a: expr.alpha } : undefined;
  }
  return undefined;
}

function luminance({ r, g, b }: Rgb): number {
  const linear = (channel: number) => {
    const value = channel / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

function contrastRatio(a: Rgb, b: Rgb): number {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high! + 0.05) / (low! + 0.05);
}

function mixRgb(from: Rgb, to: Rgb, t: number): Rgb {
  return {
    r: from.r + (to.r - from.r) * t,
    g: from.g + (to.g - from.g) * t,
    b: from.b + (to.b - from.b) * t,
    a: 1,
  };
}

function composite(top: Rgb, base: Rgb): Rgb {
  const a = top.a ?? 1;
  const channel = (x: number, y: number) => x * a + y * (1 - a);
  return {
    r: channel(top.r, base.r),
    g: channel(top.g, base.g),
    b: channel(top.b, base.b),
    a: 1,
  };
}

function withAlpha(color: Rgb, a: number): Rgb {
  return { ...color, a };
}

function splitTopLevel(text: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === "(") depth += 1;
    else if (ch === ")") depth -= 1;
    else if (ch === "," && depth === 0) {
      parts.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  parts.push(text.slice(start).trim());
  return parts;
}

function matchingParen(text: string, start: number): number {
  let depth = 0;
  for (let i = start; i < text.length; i += 1) {
    if (text[i] === "(") depth += 1;
    else if (text[i] === ")") {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

const COLOR_FN = /^(?:rgba?|hsla?|oklch|oklab|lab|lch|color|color-mix|var)\(/i;

function stopColor(arg: string): string | undefined {
  const text = arg.trim();
  if (text.length === 0) return undefined;
  if (COLOR_FN.test(text)) {
    const open = text.indexOf("(");
    const close = matchingParen(text, open);
    return close < 0 ? undefined : text.slice(0, close + 1);
  }
  const token = text.split(/\s+/)[0];
  if (!token) return undefined;
  if (/^-?\d/.test(token)) return undefined;
  if (/^(?:to|from|at|circle|ellipse)$/i.test(token)) return undefined;
  return /^[#.]|[a-z-]+$/i.test(token) ? token : undefined;
}

export function gradientStops(gradient: string): string[] {
  const layers = splitTopLevel(gradient);
  const out: string[] = [];
  for (const layer of layers) {
    const open = layer.indexOf("(");
    if (open < 0) continue;
    const close = matchingParen(layer, open);
    if (close < 0) continue;
    const args = splitTopLevel(layer.slice(open + 1, close));
    for (const arg of args) {
      const color = stopColor(arg);
      if (color) out.push(color);
    }
  }
  return out;
}

function resolveGradientCss(gradient: string, vars: Record<string, string>): string {
  return gradient
    .replace(/var\((--[a-z0-9-]+)\)/g, (whole, name: string) => vars[name] ?? whole)
    .replace(/\{([a-z0-9-]+)\}/g, (whole, name: string) => vars[name] ?? whole);
}

export interface ResolvedMaterialPreset {
  readonly name: string;
  readonly recipe: MaterialRecipe;
  readonly fill?: Rgb;
  readonly raised: boolean;
  readonly gradient?: string;
  readonly underlay?: Rgb;
  readonly edge?: Rgb;
  readonly sheen: readonly SheenSpec[];
  readonly ink: Rgb;
  readonly ownInk: boolean;
  readonly readable: boolean;
  readonly foreground: number;
  readonly muted: number;
}

const cache = new WeakMap<AppTheme, Map<string, ResolvedMaterialPreset>>();

export function resolveMaterialPreset(
  theme: AppTheme,
  mode: Mode,
  name: string,
  role?: SurfaceRole,
  explicitLayer?: SurfaceLayer,
): ResolvedMaterialPreset {
  const key = `${mode}|${name}|${role ?? "-"}`;
  if (role !== undefined && explicitLayer === undefined) {
    const byTheme = cache.get(theme);
    const cached = byTheme?.get(key);
    if (cached !== undefined) return cached;
  }
  const out = resolveMaterialPreset0(theme, mode, name, role, explicitLayer);
  if (role !== undefined && explicitLayer === undefined) {
    let byTheme = cache.get(theme);
    if (byTheme === undefined) {
      byTheme = new Map();
      cache.set(theme, byTheme);
    }
    byTheme.set(key, out);
  }
  return out;
}

function resolveMaterialPreset0(
  theme: AppTheme,
  mode: Mode,
  name: string,
  role?: SurfaceRole,
  explicitLayer?: SurfaceLayer,
): ResolvedMaterialPreset {
  const preset = findPreset(name, theme.spec.materials);
  if (preset === undefined) throw new Error(`unknown material preset "${name}"`);
  const recipe = recipeOf(preset, mode);
  const vars = varsFor(theme, mode);
  const roleSpec = role ? theme.spec.surfaces[role] : undefined;
  const layer: SurfaceLayer = explicitLayer ?? (roleSpec ? { ...roleSpec, ...roleSpec[mode] } : {});

  const page = resolveCssValue(vars.background ?? "#ffffff", vars) ?? {
    r: 255,
    g: 255,
    b: 255,
    a: 1,
  };
  const foreground = resolveCssValue(vars.foreground ?? "#000000", vars) ?? {
    r: 0,
    g: 0,
    b: 0,
    a: 1,
  };
  const backdrops = [page, mixRgb(page, foreground, 0.3)];
  const roleInk =
    resolveExpr(layer.foreground, theme, mode, vars) ??
    resolveExpr(
      (role ? (ROLE_INK[role] ?? "foreground") : "foreground") as ColorExpr,
      theme,
      mode,
      vars,
    ) ??
    foreground;
  const ink = resolveExpr(recipe.ink, theme, mode, vars) ?? roleInk;
  const ownInk = recipe.ink !== undefined;
  const muted = resolveExpr("muted-foreground", theme, mode, vars) ?? roleInk;
  const roleBackground =
    resolveExpr(layer.background, theme, mode, vars) ??
    resolveCssValue(vars.background ?? "#ffffff", vars) ??
    page;

  const fillBase = resolveExpr(recipe.fill, theme, mode, vars);
  const fillAlpha = fillBase?.a ?? 1;
  const stops = recipe.gradient
    ? gradientStops(recipe.gradient).flatMap((stop) => {
        if (/^transparent$/i.test(stop)) return [{ r: 0, g: 0, b: 0, a: 0 }];
        try {
          return [resolveCssValue(stop, vars) ?? { r: 0, g: 0, b: 0, a: 0 }];
        } catch {
          return [];
        }
      })
    : [];
  const gradientCss = recipe.gradient ? resolveGradientCss(recipe.gradient, vars) : undefined;

  const measure = (alpha: number, underlay: boolean) => {
    let foreground = Infinity;
    let mutedRatio = Infinity;
    for (const backdrop of backdrops) {
      const base = underlay ? { ...roleBackground, a: 1 } : backdrop;
      const filled = fillBase ? composite(withAlpha(fillBase, alpha), base) : base;
      const faces = stops.length > 0 ? stops.map((stop) => composite(stop, filled)) : [filled];
      for (const face of faces) {
        foreground = Math.min(foreground, contrastRatio(ink, face));
        mutedRatio = Math.min(mutedRatio, contrastRatio(muted, face));
      }
    }
    return { foreground, muted: mutedRatio };
  };
  const passes = (alpha: number, underlay: boolean): boolean => {
    const { foreground, muted: mutedRatio } = measure(alpha, underlay);
    return foreground >= TEXT && mutedRatio >= TEXT;
  };

  let alpha = fillAlpha;
  let raised = false;
  let underlay: Rgb | undefined;
  let readable = passes(alpha, false);

  if (!readable) {
    const raise = (withUnderlay: boolean) => {
      if (!fillBase) return;
      let lo = alpha;
      let hi = 1;
      for (let i = 0; i < 24; i += 1) {
        const mid = (lo + hi) / 2;
        if (passes(mid, withUnderlay)) hi = mid;
        else lo = mid;
      }
      alpha = hi;
      raised = alpha > fillAlpha + 1e-6;
      if (withUnderlay) underlay = roleBackground;
      readable = passes(alpha, withUnderlay);
    };

    if (stops.length > 0) {
      if (passes(alpha, true)) {
        underlay = roleBackground;
        readable = true;
      } else if (fillBase && passes(1, true)) {
        raise(true);
      } else {
        underlay = roleBackground;
        readable = passes(alpha, true);
      }
    } else if (fillBase && passes(1, false)) {
      raise(false);
    } else if (passes(alpha, true)) {
      underlay = roleBackground;
      readable = true;
    } else if (fillBase && passes(1, true)) {
      raise(true);
    } else if (passes(alpha, false) || fillBase) {
      underlay = roleBackground;
      readable = passes(alpha, true);
    }
  }

  const final = measure(alpha, underlay !== undefined);
  return {
    name,
    recipe,
    fill: fillBase ? withAlpha(fillBase, alpha) : undefined,
    raised,
    gradient: gradientCss,
    underlay,
    edge: resolveExpr(recipe.edge, theme, mode, vars),
    sheen: recipe.sheen ?? [],
    ink,
    ownInk,
    readable,
    foreground: final.foreground,
    muted: final.muted,
  };
}

export function rgbCss(color: Rgb): string {
  return css(color);
}

export function resolvePresetColor(theme: AppTheme, mode: Mode, value: string): Rgb | undefined {
  const vars = varsFor(theme, mode);
  if (value in vars) return resolveCssValue(vars[value]!, vars);
  try {
    return resolveCssValue(value, vars);
  } catch {
    return parseColor(value);
  }
}
