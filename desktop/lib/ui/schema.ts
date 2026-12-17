// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { BackdropMaterial } from "nsh";

import { MATERIAL_PRESETS, isMaterialRecipe, isPairedPreset } from "./materials";
import { mergeSpec } from "./merge-spec";

export type Mode = "light" | "dark";

export interface Appearance<T> {
  readonly light: T;
  readonly dark: T;
}

export interface Tiered<T> {
  readonly pointer: T;
  readonly touch: T;
}

export type TieredOrFlat<T> = T | Tiered<T>;
export type ModeOrFlat<T> = T | Appearance<T>;

export type CoreColorKey =
  | "background"
  | "card"
  | "popover"
  | "muted"
  | "foreground"
  | "muted-foreground"
  | "primary"
  | "primary-foreground"
  | "primary-ink"
  | "secondary"
  | "accent"
  | "border"
  | "line"
  | "input"
  | "ring"
  | "info"
  | "success"
  | "warning"
  | "destructive";

export type FixedColorKey = "scrim";

export type ToneColorKey = "info" | "success" | "warning" | "destructive";

export type PairedForegroundKey =
  | "card-foreground"
  | "popover-foreground"
  | "secondary-foreground"
  | "accent-foreground";

export type ChartColorKey = "chart-1" | "chart-2" | "chart-3" | "chart-4" | "chart-5";

export type DerivedColorKey = PairedForegroundKey | ChartColorKey;

export type AppearanceColorKey = CoreColorKey | DerivedColorKey;

export type AnyColorKey = CoreColorKey | FixedColorKey | PairedForegroundKey;

export interface CorePalette {
  readonly background: string;
  readonly card: string;
  readonly popover: string;
  readonly muted: string;
  readonly foreground: string;
  readonly "muted-foreground": string;
  readonly primary: string;
  readonly "primary-foreground": string;
  readonly "primary-ink"?: string;
  readonly secondary: string;
  readonly accent: string;
  readonly border: string;
  readonly line: string;
  readonly input: string;
  readonly ring: string;
  readonly info: string;
  readonly success: string;
  readonly warning: string;
  readonly destructive: string;
  readonly "card-foreground"?: string;
  readonly "popover-foreground"?: string;
  readonly "secondary-foreground"?: string;
  readonly "accent-foreground"?: string;
}

export type ColorExpr =
  | AnyColorKey
  | (string & {})
  | { readonly color: AnyColorKey; readonly alpha: number }
  | { readonly tint: "primary" | ToneColorKey; readonly alpha?: number };

export type FaceExpr = ColorExpr | { readonly surface: SurfaceRole };

export interface EdgeSpec {
  readonly color: ModeOrFlat<ColorExpr | "none">;
  readonly width: TieredOrFlat<number>;
}

export interface ElevationScale {
  readonly sm: string | null;
  readonly md: string | null;
  readonly lg: string | null;
  readonly xl: string | null;
  readonly inset: string | null;
  readonly edgeSurface?: string | null;
  readonly edgeAccent?: string | null;
}

export type ShadowPart = keyof ElevationScale;
export type ShadowExpr = ShadowPart | readonly ShadowPart[] | (string & {}) | null;

export type GlassEffectName = "regular" | "clear";

export type BlurMaterial = BackdropMaterial;

export interface SheenSpec {
  readonly x?: number;
  readonly y: number;
  readonly blur: number;
  readonly spread?: number;
  readonly color: ColorExpr;
}

export interface MaterialRecipe {
  readonly fill?: ColorExpr;
  readonly gradient?: string;
  readonly blur: number;
  readonly saturate?: number;
  readonly edge?: ColorExpr;
  readonly sheen?: readonly SheenSpec[];
  readonly ink?: ColorExpr;
}

export type MaterialPreset =
  | MaterialRecipe
  | { readonly light: MaterialRecipe; readonly dark: MaterialRecipe };

export type MaterialSpec = {
  readonly glass?: GlassEffectName;
  readonly blur: BlurMaterial;
  readonly tint?: ColorExpr;
};

export interface GradientStop {
  readonly color: ColorExpr;
  readonly at?: number | readonly [start: number, end: number];
}

export type GradientSpec =
  | {
      readonly type: "linear";
      readonly angle?: number;
      readonly repeating?: boolean;
      readonly stops: readonly GradientStop[];
    }
  | {
      readonly type: "radial";
      readonly shape?: "circle" | "ellipse";
      readonly position?: string;
      readonly repeating?: boolean;
      readonly stops: readonly GradientStop[];
    };

export type SurfaceRole =
  | "card"
  | "chrome"
  | "raised"
  | "inset"
  | "overlay"
  | "modal"
  | "hint"
  | "glass"
  | "primary";

export interface SurfaceLayer {
  readonly background?: ColorExpr | null;
  readonly foreground?: ColorExpr;
  readonly gradient?: string | null;
  readonly border?: ColorExpr | null;
  readonly borderTop?: ColorExpr | null;
  readonly borderBottom?: ColorExpr | null;
  readonly shadow?: ShadowExpr;
  readonly sheen?: readonly SheenSpec[];
  readonly material?: MaterialSpec | null;
  readonly elevation?: number | null;
}

export interface SurfaceSpec extends SurfaceLayer {
  readonly light?: Partial<SurfaceLayer>;
  readonly dark?: Partial<SurfaceLayer>;
}

export type GlassRole = "chrome" | "overlay" | "modal" | "hint" | "glass";

type SurfaceLayerFor<R extends SurfaceRole> = Omit<SurfaceLayer, "material"> &
  (R extends GlassRole
    ? { readonly material?: MaterialSpec | null }
    : { readonly material?: never });

export type RoleSurfaceSpec<R extends SurfaceRole> = SurfaceLayerFor<R> & {
  readonly light?: Partial<SurfaceLayerFor<R>>;
  readonly dark?: Partial<SurfaceLayerFor<R>>;
};

export interface Steps {
  readonly sm: number;
  readonly md: number;
  readonly lg: number;
}

export type TypeRole =
  | "micro"
  | "caption"
  | "detail"
  | "body"
  | "label"
  | "title"
  | "headline"
  | "display";

export interface TypographyMetric {
  readonly fontWeight: number;
  readonly letterSpacing: number;
}

export type EasingName =
  | "linear"
  | "out-cubic"
  | "in-cubic"
  | "in-out-cubic"
  | "standard"
  | "soft-settle"
  | "emphasized-decelerate"
  | "emphasized-accelerate"
  | "decelerate"
  | "accelerate"
  | "point-to-point";

export interface TimingSpec {
  readonly duration: number;
  readonly easing: EasingName;
}

export interface TokensSpec {
  readonly font?: {
    readonly sans?: string;
    readonly mono?: string;
  };
  readonly radius: {
    readonly control: number;
    readonly container: number;
    readonly modal: number;
    readonly curve: "continuous" | "circular";
  };
  readonly fixed: {
    readonly scrim: string;
  };
  readonly light: CorePalette;
  readonly dark: CorePalette;
  readonly tintAlpha: Appearance<number>;
  readonly tints?: Partial<Appearance<Partial<Record<"primary" | ToneColorKey, string>>>>;
}

export interface MetricsSpec {
  readonly height: Tiered<Steps>;
  readonly icon: Tiered<Steps>;
  readonly density: Tiered<{ readonly pad: number; readonly gap: number }>;
  readonly control: Tiered<{ readonly padding: number; readonly gap: number }>;
  readonly item: Tiered<{
    readonly inset: number;
    readonly pad: number;
    readonly bleed: number;
  }>;
  readonly hit: Tiered<number>;
  readonly stroke: { readonly hairline: number; readonly control: number };
  readonly typography: Record<TypeRole, TypographyMetric>;
}

export interface FeedbackSpec {
  readonly hover: {
    readonly overlay: number;
    readonly fill: ModeOrFlat<ColorExpr>;
    readonly surface: SurfaceSpec;
    readonly faceOpacity: number;
    readonly destructiveTint: number;
    readonly grow: number;
  };
  readonly press: {
    readonly scale: number;
    readonly compactScale: number;
    readonly translateY: number;
    readonly stretch: number;
    readonly follow: number;
    readonly overlay: number;
    readonly tint: number;
    readonly destructiveTint: number;
    readonly surface: SurfaceSpec;
    readonly primary: {
      readonly opacity: number;
      readonly background?: ModeOrFlat<ColorExpr> | null;
      readonly foreground?: ModeOrFlat<ColorExpr> | null;
    };
  };
  readonly focus: {
    readonly style: "halo" | "outline" | "double" | "underline";
    readonly width: number;
    readonly offset: number;
    readonly haloOpacity?: number;
    readonly innerColor?: ModeOrFlat<ColorExpr>;
  };
  readonly disabled: {
    readonly contentOpacity: number;
    readonly triggerOpacity: number;
    readonly replaceFace: boolean;
    readonly surface: SurfaceSpec;
  };
  readonly passive: {
    readonly restOpacity: number;
    readonly pressedOpacity: number;
    readonly valueOpacity: number;
  };
}

export interface MotionSpringSpec {
  readonly stiffness: number;
  readonly damping: number;
  readonly mass?: number;
}

export type SpringRole = "snappy" | "smooth" | "bouncy";

export interface MotionSpringsSpec {
  readonly snappy?: MotionSpringSpec | null;
  readonly smooth?: MotionSpringSpec | null;
  readonly bouncy?: MotionSpringSpec | null;
}

export type ThemeSwitchKind = "none" | "fade" | "dissolve" | "radial-wipe";

export interface MotionSpec {
  readonly instant: TimingSpec;
  readonly fast: TimingSpec;
  readonly base: TimingSpec;
  readonly slow: TimingSpec;
  readonly slower: TimingSpec;
  readonly spring?: MotionSpringSpec | null;
  readonly springs?: MotionSpringsSpec;
  readonly presets: {
    readonly popoverEnter: {
      readonly fromScale: number;
      readonly fromY: number;
      readonly fromBlur?: number;
      readonly timing: "fast" | "base";
      readonly spring?: boolean | SpringRole;
    };
    readonly dialogEnter: {
      readonly fromScale: number;
      readonly fromY: number;
      readonly fromBlur?: number;
      readonly timing: "fast" | "base" | "slow";
      readonly spring?: boolean | SpringRole;
    };
    readonly indicatorGlide: {
      readonly timing: "fast" | "base";
      readonly spring?: boolean | SpringRole;
    };
    readonly reveal?: {
      readonly spring?: boolean | SpringRole;
    };
    readonly press?: {
      readonly timing?: TimingSpec;
      readonly spring?: boolean | SpringRole;
    };
    readonly spin: TimingSpec;
    readonly pulse: TimingSpec;
    readonly sweep: TimingSpec;
    readonly shake: TimingSpec;
    readonly themeSwitch: {
      readonly kind: ThemeSwitchKind;
      readonly duration: number;
    };
  };
}

export type SlotCorner = number | "control" | "container" | "full";
export type SlotSize = number | readonly [number, number] | "same";

export interface TrackSpec {
  readonly face: ModeOrFlat<FaceExpr | "none">;
  readonly edge: EdgeSpec;
  readonly corner: SlotCorner;
  readonly shade: SurfaceRole | "none";
}

export interface ControlsSpec {
  readonly button: {
    readonly corner: {
      readonly sm: TieredOrFlat<SlotCorner>;
      readonly md: TieredOrFlat<SlotCorner>;
      readonly lg: TieredOrFlat<SlotCorner>;
    };
    readonly pressed: { readonly face: ModeOrFlat<FaceExpr>; readonly ink: ColorExpr };
    readonly tint: { readonly face: ModeOrFlat<FaceExpr>; readonly edge: ModeOrFlat<ColorExpr> };
    readonly secondary: { readonly face: ModeOrFlat<FaceExpr>; readonly edge: FaceExpr | "none" };
    readonly outline: { readonly face: ModeOrFlat<FaceExpr | "none">; readonly edge: FaceExpr };
    readonly destructive: { readonly edge: ColorExpr | "none" };
    readonly shade: SurfaceRole | "none";
  };
  readonly badge: {
    readonly corner: SlotCorner;
    readonly field: {
      readonly corner: SlotCorner;
      readonly face: ModeOrFlat<ColorExpr | "none">;
      readonly edge: ColorExpr | "none";
    };
  };
  readonly field: {
    readonly trigger: "field" | "button";
    readonly face: ModeOrFlat<ColorExpr>;
    readonly hover: {
      readonly face: ModeOrFlat<ColorExpr | "none">;
      readonly edge: ModeOrFlat<ColorExpr | "none">;
    };
    readonly shade: SurfaceRole | "none";
    readonly edge: Omit<EdgeSpec, "width"> & {
      readonly sides: boolean;
      readonly bottom: ModeOrFlat<ColorExpr | "none">;
    };
    readonly focus: {
      readonly line: boolean;
      readonly width: number;
      readonly shape: "edge" | "ring";
      readonly face: ModeOrFlat<ColorExpr | "none">;
    };
  };
  readonly choice: {
    readonly size: TieredOrFlat<number>;
    readonly box: TieredOrFlat<number>;
    readonly corner: TieredOrFlat<SlotCorner>;
    readonly cell: SlotCorner;
    readonly face: ModeOrFlat<FaceExpr | "none">;
    readonly shade: SurfaceRole | "none";
    readonly edge: EdgeSpec & {
      readonly disabled?: ModeOrFlat<ColorExpr | "none">;
    };
    readonly checked: { readonly face: FaceExpr | "none" };
    readonly radio: { readonly checked: { readonly face: FaceExpr | "none" } };
  };
  readonly dot: {
    readonly inset: TieredOrFlat<number>;
    readonly hover?: TieredOrFlat<number>;
    readonly pressed?: TieredOrFlat<number>;
    readonly edge?: EdgeSpec;
    readonly color?: ModeOrFlat<ColorExpr>;
  };
  readonly switch: {
    readonly size: TieredOrFlat<readonly [number, number]>;
    readonly trackOffFace: ModeOrFlat<FaceExpr>;
    readonly small: {
      readonly size: TieredOrFlat<readonly [number, number]>;
      readonly thumb: TieredOrFlat<SlotSize>;
    };
    readonly edge: Omit<EdgeSpec, "width"> & {
      readonly off: TieredOrFlat<number>;
      readonly on: TieredOrFlat<number>;
    };
    readonly thumb: {
      readonly size: TieredOrFlat<SlotSize>;
      readonly on: TieredOrFlat<SlotSize>;
      readonly press: TieredOrFlat<SlotSize>;
      readonly hover?: TieredOrFlat<SlotSize>;
      readonly pressOpacity?: number;
      readonly face: ModeOrFlat<FaceExpr>;
      readonly gradient?: ModeOrFlat<string | null>;
      readonly edge: ModeOrFlat<ColorExpr>;
      readonly shadow: ShadowExpr;
      readonly checked?: {
        readonly face?: ModeOrFlat<FaceExpr>;
        readonly edge?: ModeOrFlat<ColorExpr>;
        readonly gradient?: ModeOrFlat<string | null>;
      };
    };
  };
  readonly track: {
    readonly face: ModeOrFlat<FaceExpr>;
    readonly shade: SurfaceRole | "none";
    readonly edge: EdgeSpec;
  };
  readonly fill: {
    readonly gradient: ModeOrFlat<string | null>;
    readonly edge: ModeOrFlat<ColorExpr | "none">;
    readonly highlight: ModeOrFlat<ShadowExpr | "none">;
  };
  readonly slider: {
    readonly height: TieredOrFlat<number>;
    readonly band: TieredOrFlat<number>;
    readonly thumb: {
      readonly size: TieredOrFlat<SlotSize>;
      readonly dragging: TieredOrFlat<SlotSize>;
      readonly draggingOpacity?: number;
      readonly face: ModeOrFlat<FaceExpr>;
      readonly draggingFace?: ModeOrFlat<FaceExpr>;
      readonly gradient?: ModeOrFlat<string | null>;
      readonly edge: ModeOrFlat<ColorExpr | "none">;
      readonly shadow: ShadowExpr;
    };
  };
  readonly progress: {
    readonly height: number;
    readonly thinHeight: number;
  };
  readonly scrollbar: {
    readonly thickness: TieredOrFlat<number>;
  };
  readonly splitter: {
    readonly handleWidth: number;
  };
  readonly chart: {
    readonly mark: { readonly size: number; readonly ring: number };
    readonly legend: { readonly size: number; readonly corner: SlotCorner };
  };
  readonly spinner: {
    readonly trackOpacity: number;
  };
  readonly popup: {
    readonly corner: SlotCorner;
  };
  readonly list: {
    readonly item: {
      readonly highlight: ModeOrFlat<ColorExpr>;
      readonly selected: ModeOrFlat<ColorExpr>;
      readonly hover: ModeOrFlat<ColorExpr>;
      readonly edge: ColorExpr | "none";
    };
    readonly option: {
      readonly highlight: ModeOrFlat<ColorExpr>;
      readonly edge: ColorExpr | "none";
    };
  };
  readonly tabs: {
    readonly track: TrackSpec;
    readonly selectedWeight?: TieredOrFlat<number>;
    readonly indicator: SurfaceSpec;
  };
  readonly toolbar: {
    readonly track: TrackSpec;
  };
  readonly well: { readonly edge: ColorExpr | "none" };
}

export interface ContrastWaiver {
  readonly fg: string;
  readonly bg: string;
  readonly source: string;
}

export interface ThemeMeta {
  readonly overview?: string;
  readonly elevationNote?: string;
  readonly dos?: readonly string[];
  readonly donts?: readonly string[];
  readonly contrastWaivers?: readonly ContrastWaiver[];
  readonly scaleCitations?: Readonly<Record<string, string>>;
}

export type AccentSource = "theme" | "system";

export interface ThemeSpec {
  readonly id: string;
  readonly label: string;
  readonly accent?: AccentSource;
  readonly tokens: TokensSpec;
  readonly metrics: MetricsSpec;
  readonly elevation: Appearance<ElevationScale>;
  readonly surfaces: { readonly [R in SurfaceRole]: RoleSurfaceSpec<R> };
  readonly feedback: FeedbackSpec;
  readonly motion: MotionSpec;
  readonly controls: ControlsSpec;
  readonly materials?: Record<string, MaterialPreset>;
  readonly meta?: ThemeMeta;
}

export type DeepPartial<T> = T extends readonly unknown[]
  ? T
  : T extends { readonly pointer: infer P; readonly touch: infer Q }
    ? { readonly pointer?: DeepPartial<P>; readonly touch?: DeepPartial<Q> }
    : T extends
          | { readonly color: AnyColorKey; readonly alpha: number }
          | { readonly tint: "primary" | ToneColorKey }
          | { readonly surface: SurfaceRole }
          | { readonly duration: number; readonly easing: string }
          | MotionSpringSpec
      ? T
      : T extends MaterialPreset
        ? T
        : T extends MaterialSpec
          ? T
          : T extends object
            ? { readonly [K in keyof T]?: DeepPartial<T[K]> }
            : T;

export interface ThemePatch extends Omit<DeepPartial<ThemeSpec>, "id" | "label" | "meta"> {
  readonly id: string;
  readonly label: string;
  readonly extends: ThemeSpec;
  readonly meta?: ThemeMeta;
}

export interface NshThemeFile {
  readonly name: string;
  readonly cssVars: {
    readonly theme: Record<string, string>;
    readonly light: Record<string, string>;
    readonly dark: Record<string, string>;
  };
}

export interface AppTheme {
  readonly id: string;
  readonly label: string;
  readonly theme: NshThemeFile;
  readonly spec: ThemeSpec;
}

const CORE_KEYS: readonly CoreColorKey[] = [
  "background",
  "card",
  "popover",
  "muted",
  "foreground",
  "muted-foreground",
  "primary",
  "primary-foreground",
  "primary-ink",
  "secondary",
  "accent",
  "border",
  "line",
  "input",
  "ring",
  "info",
  "success",
  "warning",
  "destructive",
];

const PAIRED_FOREGROUNDS: readonly PairedForegroundKey[] = [
  "card-foreground",
  "popover-foreground",
  "secondary-foreground",
  "accent-foreground",
];

const CHART_KEYS: readonly ChartColorKey[] = [
  "chart-1",
  "chart-2",
  "chart-3",
  "chart-4",
  "chart-5",
];

const CHART_RAMP: readonly CoreColorKey[] = [
  "primary",
  "info",
  "success",
  "warning",
  "destructive",
];

function compilePalette(palette: CorePalette): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of CORE_KEYS) {
    if (key === "primary-ink") continue;
    out[key] = palette[key];
  }
  out["primary-ink"] = palette["primary-ink"] ?? "var(--primary)";
  for (const key of PAIRED_FOREGROUNDS) {
    out[key] = palette[key] ?? "var(--foreground)";
  }
  CHART_KEYS.forEach((key, index) => {
    out[key] = `var(--${CHART_RAMP[index]})`;
  });
  return out;
}

export function compileNshTheme(spec: ThemeSpec): NshThemeFile {
  const { font, radius, fixed, light, dark } = spec.tokens;
  const themeVars: Record<string, string> = {
    "font-sans": font?.sans ?? "system-ui",
    "font-mono": font?.mono ?? "monospace",
    radius: `${radius.control}px`,
    "radius-md": `${radius.control}px`,
    "radius-lg": `${radius.container}px`,
    "radius-xl": `${radius.modal}px`,
    scrim: fixed.scrim,
  };
  return {
    name: spec.label,
    cssVars: {
      theme: themeVars,
      light: compilePalette(light),
      dark: compilePalette(dark),
    },
  };
}

export const SHARED_TYPE_SCALE: Record<
  TypeRole,
  { readonly fontSize: Tiered<number>; readonly lineHeight: Tiered<number> }
> = {
  micro: { fontSize: { pointer: 10, touch: 10.5 }, lineHeight: { pointer: 14, touch: 14 } },
  caption: { fontSize: { pointer: 11, touch: 12 }, lineHeight: { pointer: 16, touch: 16 } },
  detail: { fontSize: { pointer: 12, touch: 13 }, lineHeight: { pointer: 16, touch: 20 } },
  body: { fontSize: { pointer: 13, touch: 15 }, lineHeight: { pointer: 20, touch: 20 } },
  label: { fontSize: { pointer: 14, touch: 15 }, lineHeight: { pointer: 20, touch: 20 } },
  title: { fontSize: { pointer: 16, touch: 16 }, lineHeight: { pointer: 24, touch: 24 } },
  headline: { fontSize: { pointer: 20, touch: 22 }, lineHeight: { pointer: 28, touch: 28 } },
  display: { fontSize: { pointer: 26, touch: 28 }, lineHeight: { pointer: 32, touch: 36 } },
};

export const EASING_BEZIERS: Record<EasingName, readonly [number, number, number, number]> = {
  linear: [0, 0, 1, 1],
  "out-cubic": [0.333333, 1, 0.666667, 1],
  "in-cubic": [0.333333, 0, 0.666667, 0],
  "in-out-cubic": [0.65, 0, 0.35, 1],
  standard: [0.2, 0, 0, 1],
  "soft-settle": [0.22, 1, 0.36, 1],
  "emphasized-decelerate": [0.05, 0.7, 0.1, 1],
  "emphasized-accelerate": [0.3, 0, 0.8, 0.15],
  decelerate: [0, 0, 0, 1],
  accelerate: [1, 0, 1, 1],
  "point-to-point": [0.55, 0.55, 0, 1],
};

function mergeTokens(base: TokensSpec, patch: ThemePatch["tokens"]): TokensSpec {
  const merged = mergeSpec(base, patch);
  if (!patch?.light && !patch?.dark) return merged;
  const clearUndeclaredInk = (
    basePalette: CorePalette,
    patchPalette?: DeepPartial<CorePalette>,
  ) => {
    if (!patchPalette) return basePalette;
    const out: Record<string, unknown> = { ...basePalette };
    for (const key of ["primary-ink", ...PAIRED_FOREGROUNDS] as const) {
      if (patchPalette[key] === undefined) delete out[key];
    }
    return out as unknown as CorePalette;
  };
  return {
    ...merged,
    light: clearUndeclaredInk(merged.light, patch.light),
    dark: clearUndeclaredInk(merged.dark, patch.dark),
    tints: patch.tints,
  };
}

function validateMaterialReferences(spec: ThemeSpec): void {
  for (const [name, preset] of Object.entries(spec.materials ?? {})) {
    if (!(name in MATERIAL_PRESETS)) {
      throw new Error(
        `theme(${spec.id}): unknown material preset "${name}"; a theme overrides only ${Object.keys(MATERIAL_PRESETS).join(", ")}`,
      );
    }
    if (!isMaterialRecipe(preset) && !isPairedPreset(preset)) {
      throw new Error(`theme(${spec.id}): material preset "${name}" is not a recipe`);
    }
  }
}

const patches = new WeakMap<AppTheme, ThemePatch>();

export function defineTheme(input: ThemeSpec | ThemePatch): AppTheme {
  let spec: ThemeSpec;
  if ("extends" in input) {
    const base = input.extends;
    const materials = mergeSpec(base.materials ?? {}, input.materials);
    spec = {
      id: input.id,
      label: input.label,
      accent:
        input.accent ??
        (input.tokens?.light?.primary !== undefined || input.tokens?.dark?.primary !== undefined
          ? "theme"
          : base.accent),
      tokens: mergeTokens(base.tokens, input.tokens),
      metrics: mergeSpec(base.metrics, input.metrics),
      elevation: mergeSpec(base.elevation, input.elevation),
      surfaces: mergeSpec(base.surfaces, input.surfaces),
      feedback: mergeSpec(base.feedback, input.feedback),
      motion: mergeSpec(base.motion, input.motion),
      controls: mergeSpec(base.controls, input.controls),
      ...(Object.keys(materials).length > 0 ? { materials } : {}),
      meta: input.meta,
    };
  } else {
    spec = input;
  }
  validateMaterialReferences(spec);
  const theme: AppTheme = {
    id: spec.id,
    label: spec.label,
    theme: compileNshTheme(spec),
    spec,
  };
  if ("extends" in input) patches.set(theme, input);
  return theme;
}

export function themePatch(theme: AppTheme): ThemePatch | undefined {
  return patches.get(theme);
}

export function inheritedSpec(theme: AppTheme): ThemeSpec | undefined {
  const patch = patches.get(theme);
  return patch === undefined ? undefined : patch.extends;
}
