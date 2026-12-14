// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, MotionSpec, StyleProp, ViewStyle } from "nsh";
import { createMotion, platform, reduceMotion, View } from "nsh";

import {
  colors,
  control,
  metrics,
  motion,
  rounded,
  stroke,
  surface,
  surfaceBody,
  surfaceBorderWidth,
  terminal,
  TERMINAL_COLUMN,
} from "./theme";
import { CheckMark } from "./icons";
import { createBlurEnter, motionClass } from "./motion";

export function backdrop(): ViewStyle {
  return { backgroundColor: colors.scrim };
}

export type PopupSide = "top" | "bottom" | "left" | "right";

export type PopupAlign = "start" | "center" | "end";

export interface PopupPositioning {
  side?: PopupSide;
  align?: PopupAlign;
  sideOffset?: number;
  collisionPadding?: number;
}

const ENTER_DISTANCE = 4;

export interface PopupSurfaceOptions {
  readonly elevation?: boolean;
}

export function popupSurface(o?: PopupSurfaceOptions): ViewStyle {
  const overlay = o?.elevation === false ? surfaceBody("overlay") : surface("overlay");
  return (
    terminal
      ? {
          ...rounded(control("popup").corner),
          borderWidth: stroke.hairline,
          padding: POPUP_PAD,
          borderColor: overlay.style.borderColor as string | undefined,
        }
      : {
          ...rounded(control("popup").corner),
          borderWidth: surfaceBorderWidth(overlay.style.borderColor as string | undefined),
          padding: POPUP_PAD,
          ...overlay.style,
        }
  );
}

export interface PopoverSurfaceOptions {
  width?: number;
  compact?: boolean;
}

export function popoverSurface(o?: PopoverSurfaceOptions): ViewStyle {
  const room: ViewStyle = terminal
    ?
      { padding: TERMINAL_COLUMN, gap: TERMINAL_COLUMN }
    : o?.compact
      ? { padding: 12, gap: 4 }
      :
        { padding: platform.desktop ? 14 : 16, gap: 12 };
  return { ...popupSurface(), ...room, width: o?.width };
}

export const itemSpacing = {
  get inset(): number {
    return terminal ? 0 : metrics.item.inset;
  },
  get pad(): number {
    return terminal ? TERMINAL_COLUMN : metrics.item.pad;
  },
  get bleed(): number {
    return terminal ? 0 : metrics.item.bleed;
  },
};

const POPUP_PAD = 4;

export function rowVerticalPad(): number {
  return Math.max(itemSpacing.inset, POPUP_PAD);
}

export function listPadding(): ViewStyle {
  return {
    paddingHorizontal: itemSpacing.inset,
    paddingVertical: itemSpacing.bleed,
  };
}

export function itemRadius(): number {
  const { inset } = itemSpacing;
  const corner = control("popup").corner;
  return inset === 0 || corner === 0 ? 0 : Math.max(2, corner - inset);
}

const origins: Record<PopupSide, string> = {
  bottom: "top",
  top: "bottom",
  left: "right",
  right: "left",
};

function popIn(side: PopupSide = "bottom", distance?: number): MotionSpec {
  const preset = motion.preset("popoverEnter");
  const resolved = distance ?? (preset.fromY !== 0 ? Math.abs(preset.fromY) : ENTER_DISTANCE);
  return motion.enterSpec("popoverEnter", { side, distance: resolved });
}

export function popInStyles(
  side: PopupSide = "bottom",
  distance?: number,
): { style: ViewStyle; starting?: ViewStyle } {
  if (terminal || reduceMotion()) return { style: {} };
  const preset = motion.preset("popoverEnter");
  const resolved = distance ?? (preset.fromY !== 0 ? Math.abs(preset.fromY) : ENTER_DISTANCE);
  const away = side === "top" || side === "left" ? resolved : -resolved;
  const slide = side === "top" || side === "bottom" ? { translateY: away } : { translateX: away };
  const blurred = preset.fromBlur > 0;
  return {
    style: {
      transformOrigin: origins[side],
      ...motion.transition(
        blurred ? "opacity, transform, filter" : "opacity, transform",
        preset.role,
        preset.spring,
      ),
    },
    starting: {
      opacity: 0,
      transform: [{ scale: preset.fromScale }, slide],
      ...(blurred ? { filter: `blur(${preset.fromBlur}px)` } : {}),
    },
  };
}

export function PopIn(props: {
  side?: PopupSide;
  class?: string;
  classList?: Record<string, boolean | null | undefined>;
  style?: StyleProp<ViewStyle>;
  testID?: string;
  children: JSX.Element;
}) {
  const m = createMotion({ enter: popIn(props.side) });
  const blur = createBlurEnter("popoverEnter");
  blur.play();

  const kids = props.children;
  return (
    <View
      testID={props.testID}
      class={props.class}
      classList={props.classList}
      style={[
        props.style ?? null,
        { transformOrigin: origins[props.side ?? "bottom"], ...m.style },
        blur.style,
      ]}
    >
      {kids}
    </View>
  );
}

export const menuIndicator = "group";

export function MenuMark(props: { tint: string; size: number }) {
  return (
    <View class={`items-center justify-center opacity-0 ${motionClass("opacity")} group-checked:opacity-100`}
      style={{ width: props.size, height: props.size }}>
      <CheckMark size={props.size - 2} weight={2.7} tint={props.tint} />
    </View>
  );
}
