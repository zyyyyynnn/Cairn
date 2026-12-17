// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewProps, ViewStyle } from "nsh";
import { reduceMotion, split, View } from "nsh";

import { alpha, control, iconSize, motion as themeMotion } from "../../lib/ui/theme";
import { joinClass, lookClasses } from "../../lib/ui/look";

export type SpinnerSize = "sm" | "default" | "lg";

export type SpinnerProps = Omit<ViewProps, "children"> & {
  size?: SpinnerSize;
  diameter?: number;
  tint: string;
};

export function Spinner(props: SpinnerProps) {
  const [, rest] = split(props, [
    "size",
    "diameter",
    "tint",
    "class",
    "classList",
    "style",
    "accessibilityLiveRegion",
    "accessibilityState",
  ]);
  const diameter = () =>
    props.diameter ??
    (props.size === "sm" ? iconSize.sm : props.size === "lg" ? iconSize.lg : iconSize.md);
  const stroke = () => Math.max(MIN_STROKE, diameter() / STROKE_SHARE);
  const look = () => lookClasses(spinnerRing(diameter, stroke, props.tint));
  return (
    <View
      {...rest}
      accessibilityLiveRegion={props.accessibilityLiveRegion ?? "polite"}
      accessibilityState={{ busy: true, ...props.accessibilityState }}
      class={joinClass(look().class, props.class)}
      classList={props.classList}
      style={[look().rest, props.style ?? null]}
    />
  );
}

const MIN_STROKE = 1.5;

const STROKE_SHARE = 8;

function grooveColor(tint: string): string {
  const opacity = control("spinner").trackOpacity;
  return opacity <= 0 ? "transparent" : alpha(tint, opacity);
}

function spinnerRing(diameter: () => number, stroke: () => number, tint: string): ViewStyle {
  return {
    width: diameter(),
    height: diameter(),
    borderRadius: diameter() / 2,
    borderWidth: stroke(),
    borderColor: grooveColor(tint),
    borderTopColor: tint,
    animationName: reduceMotion() ? undefined : "spin",
    animationDuration: themeMotion.spin.duration,
    animationTimingFunction: themeMotion.spin.cssTimingFunction ?? "linear",
    animationIterationCount: "infinite",
  };
}
