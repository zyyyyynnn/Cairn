// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { pixelRatio, type TextStyle, type ViewStyle } from "nsh";

import { CAPSULE_RADIUS } from "../corners";
import { SHARED_TYPE_SCALE, type SlotCorner, type TypeRole } from "../schema";
import { controlHeights, controlSpacing } from "../terminal-metrics";
import { colors, readToken } from "./colors";
import { activeSpec, readTiered, terminal, TERMINAL_COLUMN, TERMINAL_ROW, tier } from "./state";

export const shape = {
  get control(): number {
    return readToken("radius-md") as number;
  },
  get container(): number {
    return readToken("radius-lg") as number;
  },
  get modal(): number {
    return readToken("radius-xl") as number;
  },
  get curve(): "continuous" | "circular" {
    return activeSpec().tokens.radius.curve;
  },
};

export const cornerCurve: ViewStyle = {
  get borderCurve() {
    return shape.curve;
  },
};

export function rounded(radius: number, inset = 0): ViewStyle {
  return { borderRadius: Math.max(radius - inset, 0), ...cornerCurve };
}

export function resolveCorner(raw: SlotCorner): number {
  if (raw === "full") return CAPSULE_RADIUS;
  if (raw === "container") return shape.container;
  if (raw === "control") return shape.control;
  return raw;
}

export function buttonCorner(size: "sm" | "default" | "lg"): number {
  const step = size === "default" ? "md" : size;
  return resolveCorner(readTiered(activeSpec().controls.button.corner[step]));
}

export const font = {
  size: (role: TypeRole) => SHARED_TYPE_SCALE[role].fontSize[tier],
  lineHeight: (role: TypeRole) => SHARED_TYPE_SCALE[role].lineHeight[tier],
  weight: (role: TypeRole) =>
    activeSpec().metrics.typography[role].fontWeight as NonNullable<TextStyle["fontWeight"]>,
  letterSpacing: (role: TypeRole) => activeSpec().metrics.typography[role].letterSpacing,
  get sans(): string {
    return (readToken("font-sans") as string | undefined) ?? "system-ui";
  },
  get mono(): string {
    return (readToken("font-mono") as string | undefined) ?? "monospace";
  },
};

export function snapStroke(points: number): number {
  if (!(points > 0)) return 0;
  const ratio = pixelRatio();
  if (points < 1) return 1 / ratio;
  return Math.max(1, Math.round(points * ratio)) / ratio;
}

export const stroke = {
  get hairline() {
    return snapStroke(activeSpec().metrics.stroke.hairline);
  },
  get control() {
    return snapStroke(activeSpec().metrics.stroke.control);
  },
};

export const controlHeight = {
  get sm() {
    return controlHeights(terminal, activeSpec().metrics.height[tier], TERMINAL_ROW).sm;
  },
  get md() {
    return controlHeights(terminal, activeSpec().metrics.height[tier], TERMINAL_ROW).md;
  },
  get lg() {
    return controlHeights(terminal, activeSpec().metrics.height[tier], TERMINAL_ROW).lg;
  },
};

export const iconSize = {
  get sm() {
    return activeSpec().metrics.icon[tier].sm;
  },
  get md() {
    return activeSpec().metrics.icon[tier].md;
  },
  get lg() {
    return activeSpec().metrics.icon[tier].lg;
  },
};

export const hitTarget = (): number => activeSpec().metrics.hit[tier];

export const metrics = {
  get height() {
    return controlHeights(terminal, activeSpec().metrics.height[tier], TERMINAL_ROW);
  },
  get icon() {
    return activeSpec().metrics.icon[tier];
  },
  get density() {
    return activeSpec().metrics.density[tier];
  },
  get control() {
    return controlSpacing(terminal, activeSpec().metrics.control[tier], TERMINAL_COLUMN);
  },
  get item() {
    return activeSpec().metrics.item[tier];
  },
  get hit() {
    return activeSpec().metrics.hit[tier];
  },
  stroke,
  font,
};

export const header = {
  get headerStyle() {
    return {
      backgroundColor: colors.background,
      color: colors.foreground,
      tintColor: colors.primary,
    };
  },
};
