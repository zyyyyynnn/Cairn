// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { BackdropMaterial, MacOsBackdrop, ViewStyle, WindowsProps } from "nsh";
import { platform } from "nsh";

import { parseCssColorToRgba } from "../effects";
import { resolveMaterialPreset, rgbCss } from "../material-resolve";
import { fallbackOf } from "../materials";
import type {
  AnyColorKey,
  ControlsSpec,
  ElevationScale,
  FaceExpr,
  MaterialSpec,
  ModeOrFlat,
  ShadowExpr,
  ShadowPart,
  SheenSpec,
  SurfaceLayer,
  SurfaceRole,
  SurfaceSpec,
} from "../schema";
import { colors, resolveColor, resolveTokenAliases } from "./colors";
import { LAYERS, type Layer, layerMaterialMode, macosMaterial } from "./layers";
import { snapStroke, stroke } from "./metrics";
import { activeSpec, activeTheme, cache, isDark, readMode, terminal, tier } from "./state";

export { macosMaterial, materialMode } from "./layers";

export const EDGE_WIDTH = 1;

export type MaterialHost = "view" | "popup";

export type MaterialMode = "glass" | "native" | "css" | "opaque";

export interface MaterialModeOptions {
  readonly terminal?: boolean;
  readonly touch?: boolean;
}

function elevationScale(): ElevationScale {
  const m = cache();
  if (m.scale === undefined) {
    const scale = activeSpec().elevation;
    m.scale = isDark() ? scale.dark : scale.light;
  }
  return m.scale;
}

export function resolveShadow(shadow: ShadowExpr | undefined): string | undefined {
  if (shadow === undefined) return undefined;
  if (shadow === null) return "none";
  if (typeof shadow === "string") {
    if (shadow in elevationScale()) {
      return resolveTokenAliases(elevationScale()[shadow as ShadowPart] ?? "none");
    }
    return resolveTokenAliases(shadow);
  }
  const scale = elevationScale();
  const parts = shadow
    .map((part) => scale[part])
    .filter((s): s is string => typeof s === "string" && s.length > 0)
    .map((s) => resolveTokenAliases(s));
  return parts.length > 0 ? parts.join(", ") : "none";
}

export interface PlatformMaterialProps {
  ios?: { backdropMaterial: BackdropMaterial };
  macos?: { backdrop: MacOsBackdrop };
  windows?: WindowsProps;
  android?: { elevation?: number };
}

export interface ResolvedSurface {
  readonly style: ViewStyle;
  readonly materialStyle: ViewStyle;
  readonly ink: string;
  readonly platformProps: PlatformMaterialProps;
  readonly role?: SurfaceRole;
  readonly layer?: SurfaceLayerName;
  readonly material: MaterialSpec | null;
  readonly materialMode: MaterialMode;
}

const px = (n: number): string => (n === 0 ? "0" : `${n}px`);

function sheenShadow(sheen: SheenSpec, color: string): string {
  const spread = sheen.spread ? ` ${px(sheen.spread)}` : "";
  return `inset ${px(sheen.x ?? 0)} ${px(sheen.y)} ${px(sheen.blur)}${spread} ${color}`;
}

export function layerRole(layer: Layer): SurfaceRole | null {
  const spec = LAYERS[layer];
  return tier === "touch" ? spec.touchRole : spec.role;
}

export function layerHost(layer: Layer): MaterialHost {
  const spec = LAYERS[layer];
  return tier === "touch" ? spec.host.touch : spec.host.desktop;
}

const HOME_LAYER: Readonly<Record<SurfaceRole, Layer>> = {
  card: "base",
  raised: "base",
  inset: "base",
  primary: "base",
  chrome: "chrome",
  glass: "dock",
  modal: "modal",
  overlay: "toast",
  hint: "tooltip",
};

const VIEW_HOST: MaterialHost = "view";

interface SurfacePlace {
  readonly layer: Layer;
  readonly host: MaterialHost;
}

export function compileSurfaceLayer(
  layer: SurfaceLayer,
  options: CompileOptions = {},
): ResolvedSurface {
  const place: SurfacePlace = {
    layer: options.role === undefined ? "base" : HOME_LAYER[options.role],
    host: VIEW_HOST,
  };
  const m = cache();
  const key = `${place.layer}|${place.host}|${options.nested ? "1" : "0"}`;
  let variants = m.layers.get(layer);
  if (variants === undefined) {
    variants = new Map();
    m.layers.set(layer, variants);
  }
  const cached = variants.get(key);
  if (cached !== undefined) return cached;
  const out = compileSurfaceLayerAt(layer, options, place);
  variants.set(key, out);
  return out;
}

export type EdgeSides = {
  readonly borderTopColor?: string;
  readonly borderBottomColor?: string;
};

export function edgeSides(layer: SurfaceLayer): EdgeSides {
  const border = resolveColor(layer.border);
  const out: { borderTopColor?: string; borderBottomColor?: string } = {};
  const side = (expr: SurfaceLayer["borderTop"], key: "borderTopColor" | "borderBottomColor") => {
    const color = resolveColor(expr);
    if (color === null || color === "transparent" || color === border) return;
    out[key] = color;
  };
  side(layer.borderTop, "borderTopColor");
  side(layer.borderBottom, "borderBottomColor");
  return out;
}

interface CompileOptions {
  readonly sides?: boolean;
  readonly elevation?: boolean;
  readonly ink?: AnyColorKey;
  readonly role?: SurfaceRole;
  readonly nested?: boolean;
}

const ROLE_INK: Partial<Record<SurfaceRole, AnyColorKey>> = {
  card: "card-foreground",
  overlay: "popover-foreground",
};

function compileSurfaceLayerAt(
  layer: SurfaceLayer,
  options: CompileOptions,
  place: SurfacePlace,
): ResolvedSurface {
  const { sides = true, elevation = true, role, nested = false } = options;
  const style: ViewStyle = {};
  const material = layer.material ?? null;
  const mode: MaterialMode = layerMaterialMode(
    platform.os,
    platform.version,
    place.layer,
    place.host,
    nested,
    material,
    { terminal },
  );

  const scheme = isDark() ? "dark" : "light";
  const presetName = material === null || mode !== "css" ? undefined : fallbackOf(material);
  const preset =
    presetName === undefined
      ? undefined
      : role !== undefined
        ? resolveMaterialPreset(activeTheme(), scheme, presetName, role)
        : resolveMaterialPreset(activeTheme(), scheme, presetName, undefined, layer);

  if (preset !== undefined) {
    if (preset.underlay !== undefined) {
      style.backgroundColor = rgbCss(preset.underlay);
      if (preset.gradient !== undefined) {
        style.backgroundImage =
          preset.fill !== undefined
            ? `linear-gradient(${rgbCss(preset.fill)}, ${rgbCss(preset.fill)}), ${preset.gradient}`
            : preset.gradient;
      } else if (preset.fill !== undefined) {
        style.backgroundImage = `linear-gradient(${rgbCss(preset.fill)}, ${rgbCss(preset.fill)})`;
      }
    } else {
      if (preset.fill !== undefined) style.backgroundColor = rgbCss(preset.fill);
      if (preset.gradient !== undefined) style.backgroundImage = preset.gradient;
    }
    const filters: string[] = [];
    if (preset.recipe.blur > 0) filters.push(`blur(${preset.recipe.blur}px)`);
    if (preset.recipe.saturate !== undefined) {
      filters.push(`saturate(${Math.round(preset.recipe.saturate * 100)}%)`);
    }
    if (filters.length > 0) style.backdropFilter = filters.join(" ");
    if (preset.edge !== undefined) style.borderColor = rgbCss(preset.edge);
  } else if (material !== null && (mode === "glass" || mode === "native")) {
    if (material.tint !== undefined) {
      const tintColor = resolveColor(material.tint);
      if (tintColor !== null) {
        const [r, g, b, own] = parseCssColorToRgba(tintColor, 1);
        style.backgroundColor = `rgba(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)}, ${own})`;
      }
    }
  } else {
    const bg = resolveColor(layer.background);
    if (bg !== null) style.backgroundColor = bg;
  }
  if (preset === undefined && layer.gradient) {
    style.backgroundImage = resolveTokenAliases(layer.gradient);
  }
  const boxShadow = elevation ? resolveShadow(layer.shadow) : undefined;
  if (boxShadow !== undefined) style.boxShadow = boxShadow;
  if (preset === undefined || preset.edge === undefined) {
    const border = resolveColor(layer.border);
    if (border !== null) style.borderColor = border;
  }
  if (sides) Object.assign(style, edgeSides(layer));

  const platformProps: PlatformMaterialProps = {};
  if (elevation && typeof layer.elevation === "number") {
    platformProps.android = { elevation: layer.elevation };
  }
  if (material !== null && mode === "glass") {
    style.glassEffect = material.glass;
    if (material.tint !== undefined) {
      const tint = resolveColor(material.tint);
      if (tint !== null) style.glassTintColor = tint;
    }
  } else if (material !== null && mode === "native") {
    switch (platform.os) {
      case "ios": {
        platformProps.ios = { backdropMaterial: material.blur };
        const fallback = resolveMaterialPreset(
          activeTheme(),
          scheme,
          fallbackOf(material),
          role,
          role === undefined ? layer : undefined,
        );
        style.backdropFilter = `blur(${Math.max(fallback.recipe.blur, 1)}px)`;
        break;
      }
      case "macos": {
        const backdrop = macosMaterial(place.layer, place.host, tier === "touch");
        if (backdrop !== null) platformProps.macos = { backdrop };
        break;
      }
      case "windows":
        platformProps.windows = { backdrop: { material: "blur" } };
        break;
    }
  }

  const sheens = [...(layer.sheen ?? []), ...(preset?.sheen ?? [])];
  const lights = sheens.flatMap((s) => {
    const color = resolveColor(s.color);
    return color ? [{ s, color }] : [];
  });
  if (lights.length > 0) {
    const highlight = lights.map(({ s, color }) => sheenShadow(s, color)).join(", ");
    const existing = style.boxShadow;
    if (typeof existing === "string" && existing !== "none") {
      style.boxShadow = `${highlight}, ${resolveTokenAliases(existing)}`;
    } else {
      style.boxShadow = highlight;
    }
  }

  const presetInk = preset?.ownInk ? rgbCss(preset.ink) : undefined;
  const ink =
    presetInk ?? resolveColor(layer.foreground) ?? resolveColor(options.ink) ?? colors.foreground;
  const materialStyle: ViewStyle = style;
  const standaloneStyle: ViewStyle =
    material !== null && (mode === "glass" || mode === "native")
      ? { ...style, backgroundColor: resolveColor(layer.background) ?? colors.background }
      : style;
  return {
    style: standaloneStyle,
    materialStyle,
    ink,
    platformProps,
    material,
    materialMode: mode,
  };
}

export function mergeSurfaceSpec(spec: SurfaceSpec): SurfaceLayer {
  const m = cache();
  const cached = m.merged.get(spec);
  if (cached !== undefined) return cached;
  const mode = isDark() ? "dark" : "light";
  const merged = { ...spec, ...spec[mode] };
  m.merged.set(spec, merged);
  return merged;
}

export interface SurfaceOptions {
  readonly nested?: boolean;
}

function surfaceKey(role: SurfaceRole, options?: SurfaceOptions): string {
  return `${role}|${options?.nested ? "1" : "0"}`;
}

export interface LayerSurfaceOptions extends SurfaceOptions {
  readonly host?: MaterialHost;
}

function layerKey(layer: Layer, options?: LayerSurfaceOptions): string {
  return `layer:${layer}|${options?.nested ? "1" : "0"}|${options?.host ?? "own"}`;
}

function layerPlace(layer: Layer, options?: LayerSurfaceOptions): SurfacePlace {
  return { layer, host: options?.host ?? layerHost(layer) };
}

export function surface(role: SurfaceRole, options?: SurfaceOptions): ResolvedSurface {
  const m = cache();
  const key = surfaceKey(role, options);
  const cached = m.surfaces.get(key);
  if (cached !== undefined) return cached;
  const out: ResolvedSurface = {
    ...compileSurfaceLayerAt(
      mergeSurfaceSpec(activeSpec().surfaces[role]),
      {
        ink: ROLE_INK[role],
        role,
        nested: options?.nested ?? false,
      },
      { layer: HOME_LAYER[role], host: VIEW_HOST },
    ),
    role,
  };
  m.surfaces.set(key, out);
  return out;
}

export type SurfaceLayerName = Exclude<Layer, "base" | "sticky">;

export function layerSurface(
  layer: SurfaceLayerName,
  options?: LayerSurfaceOptions,
): ResolvedSurface {
  const role = layerRole(layer);
  if (role === null) throw new Error(`layer ${layer} has no surface role`);
  const m = cache();
  const key = layerKey(layer, options);
  const cached = m.surfaces.get(key);
  if (cached !== undefined) return cached;
  const out: ResolvedSurface = {
    ...compileSurfaceLayerAt(
      mergeSurfaceSpec(activeSpec().surfaces[role]),
      { ink: ROLE_INK[role], role, nested: options?.nested ?? false },
      layerPlace(layer, options),
    ),
    role,
    layer,
  };
  m.surfaces.set(key, out);
  return out;
}

export function layerSurfaceBody(
  layer: SurfaceLayerName,
  options?: LayerSurfaceOptions,
): ResolvedSurface {
  const role = layerRole(layer);
  if (role === null) throw new Error(`layer ${layer} has no surface role`);
  const m = cache();
  const key = layerKey(layer, options);
  const cached = m.bodies.get(key);
  if (cached !== undefined) return cached;
  const out: ResolvedSurface = {
    ...compileSurfaceLayerAt(
      mergeSurfaceSpec(activeSpec().surfaces[role]),
      { elevation: false, ink: ROLE_INK[role], role, nested: options?.nested ?? false },
      layerPlace(layer, options),
    ),
    role,
    layer,
  };
  m.bodies.set(key, out);
  return out;
}

export function surfaceBody(role: SurfaceRole, options?: SurfaceOptions): ResolvedSurface {
  const m = cache();
  const key = surfaceKey(role, options);
  const cached = m.bodies.get(key);
  if (cached !== undefined) return cached;
  const out: ResolvedSurface = {
    ...compileSurfaceLayerAt(
      mergeSurfaceSpec(activeSpec().surfaces[role]),
      {
        elevation: false,
        ink: ROLE_INK[role],
        role,
        nested: options?.nested ?? false,
      },
      { layer: HOME_LAYER[role], host: VIEW_HOST },
    ),
    role,
  };
  m.bodies.set(key, out);
  return out;
}

export function surfaceShadow(role: SurfaceRole): ViewStyle["boxShadow"] {
  const m = cache();
  if (m.shadows.has(role)) return m.shadows.get(role);
  const out = compileSurfaceLayerAt(
    mergeSurfaceSpec(activeSpec().surfaces[role]),
    { sides: false },
    { layer: HOME_LAYER[role], host: VIEW_HOST },
  ).style.boxShadow;
  m.shadows.set(role, out);
  return out;
}

export function surfaceBorderBottom(role: SurfaceRole): string | null {
  const color = resolveColor(mergeSurfaceSpec(activeSpec().surfaces[role]).borderBottom);
  return color === null || color === "transparent" ? null : color;
}

export function surfaceHasEdgeLine(role: SurfaceRole): boolean {
  const m = cache();
  const cached = m.edgeFlags.get(role);
  if (cached !== undefined) return cached;
  const out = Object.keys(edgeSides(mergeSurfaceSpec(activeSpec().surfaces[role]))).length > 0;
  m.edgeFlags.set(role, out);
  return out;
}

export function surfaceIsTranslucent(role: SurfaceRole, options?: SurfaceOptions): boolean {
  const m = cache();
  const key = surfaceKey(role, options);
  const cached = m.translucentFlags.get(key);
  if (cached !== undefined) return cached;
  const layerSpec = mergeSurfaceSpec(activeSpec().surfaces[role]);
  const material = layerSpec.material ?? null;
  const out =
    !terminal &&
    material !== null &&
    layerMaterialMode(
      platform.os,
      platform.version,
      HOME_LAYER[role],
      "view",
      options?.nested ?? false,
      material,
      {},
    ) !== "opaque";
  m.translucentFlags.set(key, out);
  return out;
}

export function layerIsTranslucent(
  layer: SurfaceLayerName,
  options?: { readonly nested?: boolean },
): boolean {
  const m = cache();
  const key = layerKey(layer, options);
  const cached = m.translucentFlags.get(key);
  if (cached !== undefined) return cached;
  const role = layerRole(layer);
  if (role === null) throw new Error(`layer ${layer} has no surface role`);
  const layerSpec = mergeSurfaceSpec(activeSpec().surfaces[role]);
  const material = layerSpec.material ?? null;
  const out =
    !terminal &&
    material !== null &&
    layerMaterialMode(
      platform.os,
      platform.version,
      layer,
      layerHost(layer),
      options?.nested ?? false,
      material,
      {},
    ) !== "opaque";
  m.translucentFlags.set(key, out);
  return out;
}

export function surfaceBorderWidth(borderColor: string | undefined): number {
  return !borderColor || borderColor === "transparent" ? 0 : stroke.hairline;
}

export interface ResolvedFill {
  readonly gradient: string | null;
  readonly edge: string | null;
  readonly highlight: string | null;
  readonly style: ViewStyle;
}

export function resolveFill(f: ControlsSpec["fill"]): ResolvedFill {
  const primary = surface("primary").style;
  const fallback =
    primary.backgroundImage ??
    (typeof primary.backgroundColor === "string"
      ? `linear-gradient(180deg, ${primary.backgroundColor} 0%, ${primary.backgroundColor} 100%)`
      : null);
  const written = readMode(f.gradient);
  const gradient = written === null ? fallback : resolveTokenAliases(written);
  const background =
    written === null && primary.backgroundImage && typeof primary.backgroundColor === "string"
      ? primary.backgroundColor
      : undefined;
  const edge = resolveColor(readMode(f.edge));
  const highlightSpec = readMode(f.highlight);
  const highlight = highlightSpec === "none" ? null : (resolveShadow(highlightSpec) ?? null);
  return {
    gradient,
    edge,
    highlight,
    style: {
      ...(background === undefined ? {} : { backgroundColor: background }),
      ...(gradient === null ? {} : { backgroundImage: gradient }),
      ...(edge === null ? { borderWidth: 0 } : { borderWidth: stroke.control, borderColor: edge }),
      ...(highlight === null ? {} : { boxShadow: highlight }),
    },
  };
}

export function fillStyle(): ViewStyle {
  return resolveFill(activeSpec().controls.fill).style;
}

function edgeShadow(
  borderColor: string | undefined,
  boxShadow: string | undefined,
  width: number,
  inset: boolean,
): string {
  const line =
    borderColor && borderColor !== "transparent"
      ? `${inset ? "inset " : ""}0 0 0 ${snapStroke(width)}px ${borderColor}`
      : undefined;
  const shade = boxShadow && boxShadow !== "none" ? boxShadow : undefined;
  const parts = [line, shade].filter((p): p is string => p !== undefined);
  return parts.length === 0 ? "none" : parts.join(", ");
}

export function optionalEdgeShadow(
  borderColor: string | undefined,
  boxShadow: string | undefined,
  width: number,
): string | undefined {
  const resolved = edgeShadow(borderColor, boxShadow, width, true);
  return resolved === "none" ? undefined : resolved;
}

export function insetEdge(
  borderColor: string | undefined,
  boxShadow: string | undefined,
  width = EDGE_WIDTH,
): string {
  return edgeShadow(borderColor, boxShadow, width, true);
}

export function outerEdge(
  borderColor: string | undefined,
  boxShadow: string | undefined,
  width = EDGE_WIDTH,
): string {
  return edgeShadow(borderColor, boxShadow, width, false);
}

export interface ResolvedFace {
  readonly kind: "surface" | "color";
  readonly style: ViewStyle;
  readonly color: string;
  readonly borderColor?: string;
  readonly ink?: string;
  readonly platformProps: PlatformMaterialProps;
  readonly surface: ResolvedSurface | null;
}

export function resolveFaceExpr(expr: FaceExpr | "none" | null | undefined): ResolvedFace | null {
  if (expr === undefined || expr === null || expr === "none") return null;
  if (typeof expr === "object" && "surface" in expr) {
    const s = surface(expr.surface);
    return {
      kind: "surface",
      style: s.style,
      color: (s.style.backgroundColor as string | undefined) ?? "transparent",
      borderColor: s.style.borderColor as string | undefined,
      ink: s.ink,
      platformProps: s.platformProps,
      surface: s,
    };
  }
  const color = resolveColor(expr);
  if (color === null) return null;
  return {
    kind: "color",
    style: { backgroundColor: color },
    color,
    platformProps: {},
    surface: null,
  };
}

function resolveFaceFill(expr: FaceExpr | "none" | null | undefined): string | null {
  return resolveFaceExpr(expr)?.color ?? null;
}

export function faceColor(expr: ModeOrFlat<FaceExpr | "none">): string | null {
  return resolveFaceFill(readMode(expr));
}

export function resolveEdge(expr: FaceExpr): ({ borderColor: string } & EdgeSides) | null {
  if (typeof expr === "object" && "surface" in expr) {
    const layer = mergeSurfaceSpec(activeSpec().surfaces[expr.surface]);
    return { borderColor: resolveColor(layer.border) ?? "transparent", ...edgeSides(layer) };
  }
  const color = resolveColor(expr);
  return color === null ? null : { borderColor: color };
}
