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

export type FixedColorKey = "scrim" | "media" | "on-media";

export type ToneColorKey = "info" | "success" | "warning" | "destructive";

export type PairedForegroundKey =
  | "card-foreground"
  | "popover-foreground"
  | "secondary-foreground"
  | "accent-foreground";

export type StatusForegroundKey =
  | "destructive-foreground"
  | "info-foreground"
  | "success-foreground"
  | "warning-foreground";

export type AnyColorKey = CoreColorKey | FixedColorKey | PairedForegroundKey | StatusForegroundKey;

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

export type SurfaceRole =
  | "card"
  | "raised"
  | "inset"
  | "overlay"
  | "modal"
  | "hint"
  | "primary";

export interface SurfaceLayer {
  readonly background?: ColorExpr | null;
  readonly foreground?: ColorExpr;
  readonly border?: ColorExpr | null;
  readonly borderTop?: ColorExpr | null;
  readonly borderBottom?: ColorExpr | null;
  readonly shadow?: ShadowExpr;
  readonly material?: null;
}

export interface SurfaceSpec extends SurfaceLayer {
  readonly light?: Partial<SurfaceLayer>;
  readonly dark?: Partial<SurfaceLayer>;
}

export interface Steps {
  readonly sm: number;
  readonly md: number;
  readonly lg: number;
}

export type TypeRole = "caption" | "detail" | "body" | "label" | "title" | "headline" | "display";

export interface TypographyMetric {
  readonly fontWeight: number;
  readonly letterSpacing: number;
}

export type EasingName =
  | "out-cubic"
  | "in-cubic"
  | "in-out-cubic"
  | "standard"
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
  readonly radius: { readonly curve: "continuous" | "circular" };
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
  readonly selected: {
    readonly faceOpacity: number;
    readonly destructiveTint: number;
  };
  readonly focus: {
    readonly style: "halo" | "outline" | "double" | "underline";
    readonly width: number;
    readonly offset: number;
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
  readonly snappy?: MotionSpringSpec;
  readonly smooth?: MotionSpringSpec;
  readonly bouncy?: MotionSpringSpec;
}

export interface MotionSpec {
  readonly state: TimingSpec;
  readonly fast: TimingSpec;
  readonly default: TimingSpec;
  readonly slow: TimingSpec;
  readonly spring?: MotionSpringSpec;
  readonly springs?: MotionSpringsSpec;
  readonly presets: {
    readonly popoverEnter: {
      readonly fromScale: number;
      readonly fromY: number;
      readonly fromBlur?: number;
      readonly exitTiming?: "state" | "fast";
      readonly timing: "fast" | "default";
      readonly spring?: boolean | SpringRole;
    };
    readonly dialogEnter: {
      readonly fromScale: number;
      readonly fromY: number;
      readonly fromBlur?: number;
      readonly exitTiming?: "state" | "fast";
      readonly timing: "fast" | "default" | "slow";
      readonly spring?: boolean | SpringRole;
    };
    readonly indicatorGlide: {
      readonly timing: "fast" | "default";
      readonly spring?: boolean | SpringRole;
    };
    readonly reveal?: {
      readonly spring?: boolean | SpringRole;
    };
    readonly press?: {
      readonly spring?: boolean | SpringRole;
    };
  };
}

export type SlotCorner = number | "control" | "container" | "full";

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
    readonly pressed: { readonly face: FaceExpr; readonly ink: ColorExpr };
    readonly secondary: { readonly face: ModeOrFlat<FaceExpr>; readonly edge: FaceExpr | "none" };
    readonly outline: { readonly face: ModeOrFlat<FaceExpr | "none">; readonly edge: FaceExpr };
    readonly destructive: { readonly edge: ColorExpr | "none" };
    readonly shade: SurfaceRole | "none";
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
      readonly hover: ModeOrFlat<ColorExpr>;
      readonly edge: ColorExpr | "none";
    };
  };
  readonly tabs: {
    readonly track: TrackSpec;
    readonly selectedWeight?: TieredOrFlat<number>;
    readonly indicator: SurfaceSpec;
  };
}

export interface ThemeSpec {
  readonly tokens: TokensSpec;
  readonly metrics: MetricsSpec;
  readonly elevation: Appearance<ElevationScale>;
  readonly surfaces: Record<SurfaceRole, SurfaceSpec>;
  readonly feedback: FeedbackSpec;
  readonly motion: MotionSpec;
  readonly controls: ControlsSpec;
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
      : T extends object
        ? { readonly [K in keyof T]?: DeepPartial<T[K]> }
        : T;

export const SHARED_TYPE_SCALE: Record<
  TypeRole,
  { readonly fontSize: Tiered<number>; readonly lineHeight: Tiered<number> }
> = {
  caption: { fontSize: { pointer: 11, touch: 12 }, lineHeight: { pointer: 16, touch: 16 } },
  detail: { fontSize: { pointer: 12, touch: 13 }, lineHeight: { pointer: 16, touch: 20 } },
  body: { fontSize: { pointer: 13, touch: 15 }, lineHeight: { pointer: 20, touch: 20 } },
  label: { fontSize: { pointer: 14, touch: 15 }, lineHeight: { pointer: 20, touch: 20 } },
  title: { fontSize: { pointer: 16, touch: 16 }, lineHeight: { pointer: 24, touch: 24 } },
  headline: { fontSize: { pointer: 20, touch: 22 }, lineHeight: { pointer: 28, touch: 28 } },
  display: { fontSize: { pointer: 26, touch: 28 }, lineHeight: { pointer: 32, touch: 36 } },
};

export const EASING_BEZIERS: Record<EasingName, readonly [number, number, number, number]> = {
  "out-cubic": [0.333333, 1, 0.666667, 1],
  "in-cubic": [0.333333, 0, 0.666667, 0],
  "in-out-cubic": [0.65, 0, 0.35, 1],
  standard: [0.2, 0, 0, 1],
  "emphasized-decelerate": [0.05, 0.7, 0.1, 1],
  "emphasized-accelerate": [0.3, 0, 0.8, 0.15],
  decelerate: [0, 0, 0, 1],
  accelerate: [1, 0, 1, 1],
  "point-to-point": [0.55, 0.55, 0, 1],
};

export function defineTheme({ extends: base, ...overrides }: DeepPartial<ThemeSpec> & { extends: ThemeSpec }) {
  return { spec: mergeSpec(base, overrides) };
}
