// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewStyle } from "nsh";
import { reduceMotion, signal } from "nsh";

import { motion as themeMotion, terminal, type MotionSpringSpec, type Timing } from "./theme";

export function cssMotion(
  m: Timing,
  spring?: MotionSpringSpec,
): {
  transitionDuration?: number;
  transitionTimingFunction: ViewStyle["transitionTimingFunction"];
} {
  if (spring && !reduceMotion()) {
    return { transitionTimingFunction: themeMotion.springCss(spring) };
  }
  const curve = m.timingFunction;
  return {
    transitionDuration: m.duration,
    transitionTimingFunction: Array.isArray(curve)
      ? `cubic-bezier(${curve.join(", ")})`
      : "ease-out",
  };
}

export function motionClass(property = "all", timing: Timing = themeMotion.state): string {
  const curve = timing.timingFunction;
  const ease = Array.isArray(curve) ? `ease-[cubic-bezier(${curve.join(",")})]` : "ease-out";
  return `transition-${property} duration-[${timing.duration}ms] ${ease} motion-reduce:transition-none`;
}

export function pressTransition(also?: string): ViewStyle {
  const spring = themeMotion.pressSpring;
  return {
    transitionProperty: also ? `${also}, transform` : "transform",
    ...cssMotion(themeMotion.state, spring && !reduceMotion() ? spring : undefined),
  };
}

export function buttonStateTransition(): ViewStyle {
  return pressTransition("background-color, border-color, box-shadow, opacity");
}

export interface BlurEnter {
  readonly play: () => void;
  readonly style: ViewStyle;
}

export function createBlurEnter(name: Parameters<typeof themeMotion.preset>[0]): BlurEnter {
  const radius = signal<number | null>(null);
  return {
    play() {
      const { fromBlur } = themeMotion.preset(name);
      if (terminal || reduceMotion() || fromBlur <= 0) {
        radius.set(null);
        return;
      }
      radius.set(fromBlur);
      requestAnimationFrame(() => requestAnimationFrame(() => radius.set(0)));
    },
    get style(): ViewStyle {
      const now = radius();
      if (now === null) return {};
      const preset = themeMotion.preset(name);
      return {
        filter: `blur(${now}px)`,
        ...(now === 0
          ? themeMotion.transition("filter", preset.role)
          : { transitionProperty: "none" }),
      };
    },
  };
}
