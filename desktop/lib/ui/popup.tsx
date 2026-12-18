// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, TextStyle, ViewStyle } from "nsh";
import { horizontalSizeClass, platform, reduceMotion, View } from "nsh";

import {
  colors,
  control,
  font,
  metrics,
  motion,
  rounded,
  shape,
  stroke,
  surfaceBorderWidth,
  terminal,
  TERMINAL_COLUMN,
} from "./theme";
import { CheckMark } from "./icons";
import { layerFrameLook, layerMaterial } from "./layer";
import { joinClass, lookClasses } from "./look";
import { motionClass, presetFrameStyles } from "./motion";
import { SurfaceFrame } from "./surface";
import { pointer } from "./utils";

export type MenuPresentation = "auto" | "popover" | "sheet";

export function menuIsPopup(): boolean {
  return (
    pointer ||
    (platform.os === "ios" &&
      platform.idiom === "pad" &&
      !platform.catalyst &&
      horizontalSizeClass() === "regular")
  );
}

export function menuPresentsPopup(presentation?: MenuPresentation): boolean {
  return presentation === "popover" || (presentation !== "sheet" && menuIsPopup());
}

interface DialogTextLook {
  class: string;
  rest: TextStyle | undefined;
}

export function dialogTitle(): DialogTextLook {
  return lookClasses({
    fontSize: platform.desktop ? 17 : 20,
    fontWeight: font.weight("title"),
    color: colors.foreground,
  });
}

export function dialogText(): DialogTextLook {
  return lookClasses({
    fontSize: font.size("body"),
    lineHeight: font.lineHeight("body"),
    color: colors.mutedForeground,
  });
}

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

const popInDistance = (fromY: number, distance?: number): number =>
  distance ?? (fromY !== 0 ? Math.abs(fromY) : ENTER_DISTANCE);

const DOT = 6;

interface PopupSurfaceOptions {
  readonly elevation?: boolean;
}

export function popupSurface(o?: PopupSurfaceOptions): ViewStyle {
  const overlay = layerMaterial("popover", o).style;
  if (terminal) {
    return {
      ...rounded(control("popup").corner),
      borderWidth: stroke.hairline,
      padding: POPUP_PAD,
      borderColor: overlay.borderColor as string | undefined,
    };
  }
  return {
    ...rounded(control("popup").corner),
    borderWidth: surfaceBorderWidth(overlay.borderColor as string | undefined),
    padding: POPUP_PAD,
    ...overlay,
  };
}

interface PopoverSurfaceOptions {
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

const SHEET_GRABBER_WIDTH = 36;
const SHEET_GRABBER_HEIGHT = 5;

export function sheetGrabber(): ViewStyle {
  return {
    width: SHEET_GRABBER_WIDTH,
    height: SHEET_GRABBER_HEIGHT,
    borderRadius: Math.ceil(SHEET_GRABBER_HEIGHT / 2),
    alignSelf: "center",
    backgroundColor: colors.border,
  };
}

export function sheetTopBand(): { paddingTop: number; gap: number } {
  const corner = Number(shape.modal);
  return { paddingTop: Math.max(Number.isFinite(corner) ? corner : 0, 8), gap: 14 };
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

export function popInStyles(
  side: PopupSide = "bottom",
  distance?: number,
): { style: ViewStyle; starting?: ViewStyle; ending?: ViewStyle } {
  if (terminal || reduceMotion()) return { style: {} };
  const preset = motion.preset("popoverEnter");
  const resolved = popInDistance(preset.fromY, distance);
  const frames = presetFrameStyles("popoverEnter", {
    side,
    distance: resolved,
    fromScale: preset.fromScale,
  });
  return { ...frames, style: { transformOrigin: origins[side], ...frames.style } };
}

export function PopIn(props: {
  class?: string;
  classList?: Record<string, boolean | null | undefined>;
  style?: StyleProp<ViewStyle>;
  testID?: string;
  children: JSX.Element;
}) {
  const base = lookClasses(popupSurface());
  return (
    <SurfaceFrame
      look={layerFrameLook("popover")}
      testID={props.testID}
      class={joinClass(base.class, props.class)}
      classList={props.classList}
      style={[base.rest, props.style ?? null]}
    >
      {props.children}
    </SurfaceFrame>
  );
}

export const menuIndicator = "group";

function menuMarkClass(): string {
  return `scale-75 items-center justify-center opacity-0 ${motionClass(["opacity", "transform"])} group-checked:scale-100 group-checked:opacity-100`;
}

export function MenuMark(props: { kind?: "check" | "dot"; tint: string; size?: number }) {
  const size = () => props.size ?? 16;
  return (
    <View class={menuMarkClass()} style={{ width: size(), height: size() }}>
      {props.kind === "dot" ? (
        <View
          style={{ width: DOT, height: DOT, borderRadius: DOT / 2, backgroundColor: props.tint }}
        />
      ) : (
        <CheckMark size={size() - 2} weight={2.7} tint={props.tint} />
      )}
    </View>
  );
}
