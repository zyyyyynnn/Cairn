// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { AccessibilityRole, JSX, StyleProp, ViewProps, ViewStyle } from "nsh";
import { context, split, untracked, View } from "nsh";
import { titleBar } from "nsh/desktop";

import {
  CAPSULE_RADIUS,
  colors,
  control,
  layerSurface,
  rounded,
  shape,
  stroke,
  surface,
  surfaceBody,
  surfaceBorderWidth,
  terminal,
  TERMINAL_COLUMN,
  TERMINAL_GAP,
  TERMINAL_ROW,
  type ResolvedSurface,
  type SurfaceLayerName,
  type SurfaceRole,
} from "./theme";
import { lookClasses } from "./look";
import { density } from "./sizes";

export const BODY_BLEED = terminal ? 0 : 8;

export function titleBarInset(edge: "top" | "bottom" | "left" | "right"): number {
  const bar = titleBar();
  const height = bar.height > 0 ? bar.height : 0;
  if (height === 0) return 0;
  if (edge === "left") return bar.left > 0 ? height : 0;
  if (edge === "right") return bar.right > 0 ? height : 0;
  return height;
}

interface CardSurfaceOptions {
  padded?: boolean;
  corner?: number;
  elevation?: boolean;
  terminalBox?: boolean;
}

export function cardSurface(o?: CardSurfaceOptions): ViewStyle {
  if (terminal && o?.terminalBox !== false) {
    return {
      borderWidth: stroke.hairline,
      borderColor: colors.border,
      paddingVertical: TERMINAL_ROW - 1,
      paddingHorizontal: 2 * TERMINAL_COLUMN - 1,
    };
  }
  const card = (o?.elevation === false ? surfaceBody("card") : surface("card")).style;
  return {
    ...card,
    ...rounded(o?.corner ?? shape.container),
    borderWidth: surfaceBorderWidth(card.borderColor as string | undefined),
    ...(o?.padded ? { padding: density.pad } : {}),
  };
}

const RADIUS_STEP: Record<string, number> = {
  none: 0,
  xs: 2,
  sm: 4,
  "2xl": 16,
  "3xl": 24,
};

const REM_POINTS = 16;

const RADIUS_SIDES: Record<string, readonly number[]> = {
  t: [0, 1],
  r: [1, 2],
  b: [2, 3],
  l: [0, 3],
  tl: [0],
  tr: [1],
  br: [2],
  bl: [3],
  s: [0, 3],
  e: [1, 2],
  ss: [0],
  se: [1],
  ee: [2],
  es: [3],
};

function classRadius(value: string): number | undefined {
  if (value === "full") return CAPSULE_RADIUS;
  if (value === "md" || value === "(--radius)" || value === "(--radius-md)") return shape.control;
  if (value === "lg" || value === "(--radius-lg)") return shape.container;
  if (value === "xl" || value === "(--radius-xl)") return shape.modal;
  if (value.startsWith("[") && value.endsWith("]")) {
    const raw = value.slice(1, -1);
    const rem = raw.endsWith("rem");
    const points = Number(raw.replace(/(?:px|rem)$/, "")) * (rem ? REM_POINTS : 1);
    return raw !== "" && Number.isFinite(points) ? points : undefined;
  }
  return RADIUS_STEP[value];
}

export function classCornerStyle(
  className?: string | null,
  classList?: Record<string, boolean | null | undefined>,
): ViewStyle | undefined {
  const corners: (number | undefined)[] = [undefined, undefined, undefined, undefined];
  let stated = false;
  const read = (name: string) => {
    if (name.includes(":")) return;
    if (name === "rounded") {
      for (let i = 0; i < corners.length; i++) corners[i] = shape.control;
      stated = true;
      return;
    }
    const match = /^rounded(?:-(tl|tr|br|bl|ss|se|ee|es|t|r|b|l|s|e))?-(.+)$/.exec(name);
    if (!match) return;
    const radius = classRadius(match[2]!);
    if (radius === undefined) return;
    const sides = match[1] ? RADIUS_SIDES[match[1]] : [0, 1, 2, 3];
    if (!sides) return;
    for (const side of sides) corners[side] = radius;
    stated = true;
  };
  for (const name of className?.split(/\s+/) ?? []) if (name) read(name);
  for (const [name, on] of Object.entries(classList ?? {})) if (on) read(name);
  if (!stated) return undefined;
  const style: ViewStyle = {};
  if (corners[0] !== undefined) style.borderTopLeftRadius = corners[0];
  if (corners[1] !== undefined) style.borderTopRightRadius = corners[1];
  if (corners[2] !== undefined) style.borderBottomRightRadius = corners[2];
  if (corners[3] !== undefined) style.borderBottomLeftRadius = corners[3];
  return style;
}

const GlassContext = context<() => boolean>(() => false);

function drawnSurface(look: ResolvedSurface, nested = false): ResolvedSurface {
  if (!nested || look.material === null) return look;
  if (look.layer !== undefined) return layerSurface(look.layer, { nested: true });
  if (look.role === undefined) return look;
  return surface(look.role, { nested: true });
}

interface HostMaterial {
  readonly style: ViewStyle;
  readonly props: ResolvedSurface["platformProps"];
}

export function hostMaterial(look: ResolvedSurface, nested = false): HostMaterial {
  const drawn = drawnSurface(look, nested);
  return { style: { ...drawn.materialStyle }, props: drawn.platformProps };
}

interface SurfaceFrameProps extends Omit<ViewProps, "children"> {
  readonly look: ResolvedSurface;
  readonly children?: JSX.Element;
}

export function SurfaceFrame(props: SurfaceFrameProps) {
  const [, rest] = split(props, ["look", "children"]);
  const parent = GlassContext();
  const look = () => drawnSurface(props.look, parent());
  const ownsGlass = untracked(() => props.look.material !== null);
  const inside = () => ownsGlass || parent();
  const frameStyle = () => {
    if (props.look.material === null || !parent()) return rest.style;
    const resolved = look();
    const baseStyle = Array.isArray(rest.style)
      ? [...rest.style]
      : rest.style != null
        ? [rest.style]
        : [];
    return [
      ...baseStyle,
      {
        backgroundColor: resolved.materialStyle.backgroundColor,
        backdropFilter: resolved.materialStyle.backdropFilter,
        glassEffect: resolved.materialStyle.glassEffect,
        glassTintColor: resolved.materialStyle.glassTintColor,
      },
    ];
  };
  return (
    <GlassContext.Provider value={inside}>
      <View
        ios={look().platformProps.ios}
        macos={look().platformProps.macos}
        windows={look().platformProps.windows}
        android={look().platformProps.android}
        {...rest}
        style={frameStyle()}
      >
        {props.children}
      </View>
    </GlassContext.Provider>
  );
}

export function buttonMaterial(
  variant: string,
  on: boolean,
  disabled: boolean,
): ResolvedSurface | null {
  if (disabled || variant === "default" || variant === "destructive") return null;
  const button = control("button");
  if (on) return button.pressed.face?.surface ?? null;
  if (variant === "outline") return button.outline.resolvedFace?.surface ?? null;
  if (variant === "secondary") return button.secondary.face?.surface ?? null;
  return null;
}

export type ViewSurfaceRole = Exclude<
  SurfaceRole,
  "chrome" | "glass" | "modal" | "overlay" | "hint"
>;

export type ThemedSurfaceProps = Omit<ViewProps, "role" | "style" | "children"> &
  (
    | {
        readonly role: ViewSurfaceRole;
        readonly layer?: never;
      }
    | {
        readonly layer: SurfaceLayerName;
        readonly role?: never;
      }
  ) & {
    readonly accessibilityRole?: AccessibilityRole | null;
    readonly style?: StyleProp<ViewStyle>;
    readonly children?: JSX.Element;
  };

export function ThemedSurface(props: ThemedSurfaceProps) {
  const [, rest] = split(props, ["role", "layer", "accessibilityRole", "style", "children"]);
  const look = () =>
    props.layer !== undefined ? layerSurface(props.layer, { host: "view" }) : surface(props.role);
  return (
    <SurfaceFrame
      {...rest}
      look={look()}
      role={props.accessibilityRole ?? undefined}
      style={[look().materialStyle, props.style ?? null]}
    >
      {props.children}
    </SurfaceFrame>
  );
}

export interface ProgressiveBlurOptions {
  readonly edge?: "top" | "bottom";
  readonly blur?: number;
  readonly fadeStop?: number;
}

function progressiveBlurStyle(options?: ProgressiveBlurOptions): ViewStyle {
  const edge = options?.edge ?? "top";
  const blur = options?.blur ?? 20;
  const fadeStop = Math.round((options?.fadeStop ?? 0.68) * 100);
  // color: mask coverage (opaque at the edge), not a paint
  const mask = `linear-gradient(${edge === "bottom" ? "to top" : "to bottom"}, black 0%, transparent ${fadeStop}%)`;
  return {
    backdropFilter: `blur(${blur}px)`,
    maskImage: mask,
  };
}

export interface ProgressiveBlurProps extends ProgressiveBlurOptions {
  readonly class?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly testID?: string;
}

export function ProgressiveBlur(props: ProgressiveBlurProps) {
  if (terminal) return null;
  return (
    <View
      class={props.class}
      testID={props.testID}
      style={[
        {
          pointerEvents: "none",
          position: "absolute",
          start: 0,
          end: 0,
          height: 64,
          ...(props.edge === "bottom" ? { bottom: 0 } : { top: 0 }),
          ...progressiveBlurStyle({ edge: props.edge, blur: props.blur, fadeStop: props.fadeStop }),
        },
        props.style ?? null,
      ]}
    />
  );
}

interface ToolbarTrackOptions {
  vertical?: boolean;
}

export function toolbarTrack(o?: ToolbarTrackOptions): ViewStyle {
  return {
    flexDirection: o?.vertical ? "column" : "row",
    alignItems: o?.vertical && terminal ? "flex-start" : "center",
    gap: terminal ? TERMINAL_GAP : 2,
    flexWrap: terminal && !o?.vertical ? "wrap" : undefined,
    padding: 3,
    ...rounded(control("toolbar").track.corner),
    ...control("toolbar").track.style,
  };
}

export function dialogPage(fill: ViewStyle["backgroundColor"] = colors.background): {
  class: string;
  style: ViewStyle;
} {
  const page = lookClasses({
    borderWidth: 0,
    borderColor: "transparent",
    borderRadius: 0,
    boxShadow: "none",
    ...(terminal ? {} : { backgroundColor: fill }),
  });
  return {
    class: page.class,
    style: {
      flex: 1,
      margin: 0,
      width: "100%",
      maxWidth: "100%",
      maxHeight: "100%",
      padding: 0,
      gap: 0,
      ...page.rest,
    },
  };
}
