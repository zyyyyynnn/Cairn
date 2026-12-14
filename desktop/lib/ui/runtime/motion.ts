// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.
import type {
  AnimatedValue,
  Easing as EasingCurve,
  MotionSpec as NshMotionSpec,
  ViewStyle,
} from "nsh";
import { computed, createAnimatedValue, Easing, effect, reduceMotion } from "nsh";
import { EASING_BEZIERS, type MotionSpringSpec, type SpringRole, type TimingSpec } from "../schema";
import { activeSpec, cache } from "./state";

export interface Timing {
  readonly duration: number;
  readonly timingFunction: EasingCurve;
}

const EASINGS: Record<keyof typeof EASING_BEZIERS, EasingCurve> = {
  "out-cubic": Easing.out(Easing.cubic),
  "in-cubic": Easing.in(Easing.cubic),
  "in-out-cubic": Easing.inOut(Easing.cubic),
  standard: Easing.bezier(0.2, 0, 0, 1),
  "emphasized-decelerate": Easing.bezier(0.05, 0.7, 0.1, 1),
  "emphasized-accelerate": Easing.bezier(0.3, 0, 0.8, 0.15),
  decelerate: Easing.bezier(0, 0, 0, 1),
  accelerate: Easing.bezier(1, 0, 1, 1),
  "point-to-point": Easing.bezier(0.55, 0.55, 0, 1),
};

function resolveTiming(spec: TimingSpec): Timing {
  return {
    duration: spec.duration,
    timingFunction: EASINGS[spec.easing],
  };
}

const motionRole = (read: () => TimingSpec): Timing => {
  const current = computed(() => resolveTiming(read()));
  return {
    get duration() {
      return current().duration;
    },
    get timingFunction() {
      return current().timingFunction;
    },
  };
};

export type MotionPresetName = "popoverEnter" | "dialogEnter";
export type EnterSide = "top" | "bottom" | "left" | "right";

function resolveSpringSetting(
  setting: boolean | SpringRole | undefined,
): MotionSpringSpec | undefined {
  if (!setting || reduceMotion()) return undefined;
  if (setting === true) return activeSpec().motion.spring;
  return motion.springOf(setting);
}

function presetSpec(
  name: MotionPresetName,
  options: { readonly side?: EnterSide; readonly distance?: number } | undefined,
  exit: boolean,
): NshMotionSpec {
  const p = motion.preset(name);
  if (reduceMotion()) {
    return { duration: 0, keyframes: { opacity: [1, 1] } };
  }
  const distance = options?.distance ?? (p.fromY !== 0 ? Math.abs(p.fromY) : 0);
  const side = options?.side ?? (p.fromY < 0 ? "top" : "bottom");
  const away =
    options?.side !== undefined
      ? side === "top" || side === "left"
        ? distance
        : -distance
      : p.fromY !== 0
        ? p.fromY
        : -distance;
  const axis = side === "top" || side === "bottom" ? "translateY" : "translateX";
  const frames = <T extends number>(from: T, to: number): [number, number] =>
    exit ? [to, from] : [from, to];
  const timing = exit ? motion[p.exitRole] : p.timing;
  return {
    duration: timing.duration,
    easing: timing.timingFunction,
    ...(!exit && p.spring ? { spring: p.spring } : {}),
    keyframes: {
      opacity: frames(0, 1),
      ...(p.fromScale === 1 ? {} : { scale: frames(p.fromScale, 1) }),
      ...(away === 0 ? {} : { [axis]: frames(away, 0) }),
    },
  };
}

export const motion = {
  fast: motionRole(() => activeSpec().motion.fast),
  default: motionRole(() => activeSpec().motion.default),
  slow: motionRole(() => activeSpec().motion.slow),
  state: motionRole(() => activeSpec().motion.state),
  get spring(): MotionSpringSpec | undefined {
    return activeSpec().motion.spring;
  },

  springOf(role?: SpringRole): MotionSpringSpec | undefined {
    const spec = activeSpec().motion;
    if (role && spec.springs?.[role]) return spec.springs[role];
    return spec.spring;
  },

  springCss(spring: MotionSpringSpec): `spring(${string})` {
    if (spring.mass === undefined || spring.mass === 1) {
      return `spring(${spring.stiffness}, ${spring.damping})`;
    }
    return `spring(${spring.stiffness}, ${spring.damping}, ${spring.mass})`;
  },

  get revealSpring(): MotionSpringSpec | undefined {
    return resolveSpringSetting(activeSpec().motion.presets.reveal?.spring);
  },

  get pressSpring(): MotionSpringSpec | undefined {
    return resolveSpringSetting(activeSpec().motion.presets.press?.spring);
  },
  preset(name: MotionPresetName) {
    const m = activeSpec().motion;
    const p = m.presets[name];
    const reduced = reduceMotion();
    return {
      fromScale: reduced ? 1 : p.fromScale,
      fromY: reduced ? 0 : p.fromY,
      fromBlur: reduced ? 0 : (p.fromBlur ?? 0),
      role: p.timing,
      exitRole: p.exitTiming === "fast" ? ("fast" as const) : p.timing,
      timing: motion[p.timing],
      spring: resolveSpringSetting(p.spring),
    };
  },

  enterSpec(
    name: MotionPresetName,
    options?: { readonly side?: EnterSide; readonly distance?: number },
  ): NshMotionSpec {
    return presetSpec(name, options, false);
  },

  exitSpec(
    name: MotionPresetName,
    options?: { readonly side?: EnterSide; readonly distance?: number },
  ): NshMotionSpec {
    return presetSpec(name, options, true);
  },

  get indicatorGlide(): { readonly timing: Timing; readonly spring: MotionSpringSpec | undefined } {
    const g = activeSpec().motion.presets.indicatorGlide;
    return {
      timing: motion[g.timing],
      spring: resolveSpringSetting(g.spring),
    };
  },
  transition(
    properties: string,
    role: "state" | "fast" | "default" | "slow" = "state",
    spring?: MotionSpringSpec,
  ): ViewStyle {
    if (reduceMotion()) return { transitionProperty: "none" };
    const m = cache();
    const key = spring
      ? `${properties}|spring:${spring.stiffness}:${spring.damping}:${spring.mass ?? 1}`
      : `${properties}|${role}`;
    const cached = m.transitions.get(key);
    if (cached !== undefined) return cached;
    let out: ViewStyle;
    if (spring) {
      out = {
        transitionProperty: properties,
        transitionTimingFunction: motion.springCss(spring),
      };
    } else {
      const spec = activeSpec().motion[role];
      const [x1, y1, x2, y2] = EASING_BEZIERS[spec.easing];
      out = {
        transitionProperty: properties,
        transitionDuration: spec.duration,
        transitionTimingFunction: `cubic-bezier(${x1}, ${y1}, ${x2}, ${y2})`,
      };
    }
    m.transitions.set(key, out);
    return out;
  },
};

export function animate(
  value: AnimatedValue,
  to: number,
  config: Timing & { readonly spring?: MotionSpringSpec } = motion.default,
): Promise<{ finished: boolean }> {
  if (reduceMotion()) {
    value.set(to);
    return Promise.resolve({ finished: true });
  }
  if (config.spring) {
    return value.spring(to, config.spring);
  }
  return value.timing(to, { duration: config.duration, easing: config.timingFunction });
}

export function follow(target: () => number, config: Timing = motion.fast): AnimatedValue {
  const initial = target();
  const v = createAnimatedValue(initial);
  let shown = initial;
  effect(() => {
    const next = target();
    if (next === shown) return;
    shown = next;
    void animate(v, next, config);
  });
  return v;
}
