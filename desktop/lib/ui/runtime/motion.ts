// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type {
  AnimatedValue,
  Easing as EasingCurve,
  MotionSpec as NshMotionSpec,
  ViewStyle,
} from "nsh";
import { computed, createAnimatedValue, Easing, effect, reduceMotion } from "nsh";

import { resolveTransitionShader } from "../effects";
import {
  EASING_BEZIERS,
  type MotionSpringSpec,
  type SpringRole,
  type ThemeSwitchKind,
  type TimingSpec,
} from "../schema";
import { activeSpec, cache } from "./state";

export type CssTimingFunction =
  | "linear"
  | `cubic-bezier(${number}, ${number}, ${number}, ${number})`;

export interface Timing {
  readonly duration: number;
  readonly timingFunction: EasingCurve;
  readonly cssTimingFunction?: CssTimingFunction;
}

const EASINGS: Record<keyof typeof EASING_BEZIERS, EasingCurve> = {
  linear: Easing.linear,
  "out-cubic": Easing.out(Easing.cubic),
  "in-cubic": Easing.in(Easing.cubic),
  "in-out-cubic": Easing.inOut(Easing.cubic),
  standard: Easing.bezier(0.2, 0, 0, 1),
  "soft-settle": Easing.bezier(0.22, 1, 0.36, 1),
  "emphasized-decelerate": Easing.bezier(0.05, 0.7, 0.1, 1),
  "emphasized-accelerate": Easing.bezier(0.3, 0, 0.8, 0.15),
  decelerate: Easing.bezier(0, 0, 0, 1),
  accelerate: Easing.bezier(1, 0, 1, 1),
  "point-to-point": Easing.bezier(0.55, 0.55, 0, 1),
};

function resolveTiming(spec: TimingSpec): Timing {
  const [x1, y1, x2, y2] = EASING_BEZIERS[spec.easing];
  const cssTimingFunction: CssTimingFunction =
    spec.easing === "linear" ? "linear" : `cubic-bezier(${x1}, ${y1}, ${x2}, ${y2})`;
  return {
    duration: spec.duration,
    timingFunction: EASINGS[spec.easing],
    cssTimingFunction,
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
    get cssTimingFunction() {
      return current().cssTimingFunction;
    },
  };
};

export type MotionTimingRole = "instant" | "fast" | "base" | "slow" | "slower";
export type MotionPresetName = "popoverEnter" | "dialogEnter";

const EXIT_ROLE: Record<MotionTimingRole, MotionTimingRole> = {
  instant: "instant",
  fast: "instant",
  base: "fast",
  slow: "base",
  slower: "slow",
};

type EasingName = keyof typeof EASING_BEZIERS;

const EXIT_EASING: Record<EasingName, EasingName> = {
  linear: "linear",
  "out-cubic": "in-cubic",
  "in-cubic": "in-cubic",
  "in-out-cubic": "in-cubic",
  "soft-settle": "in-cubic",
  standard: "emphasized-accelerate",
  "emphasized-decelerate": "emphasized-accelerate",
  "emphasized-accelerate": "emphasized-accelerate",
  decelerate: "accelerate",
  accelerate: "accelerate",
  "point-to-point": "accelerate",
};

export function exitRole(role: MotionTimingRole): MotionTimingRole {
  return EXIT_ROLE[role];
}
export type EnterSide = "top" | "bottom" | "left" | "right";

function resolveSpringSetting(
  setting: boolean | SpringRole | undefined,
): MotionSpringSpec | undefined {
  if (!setting || reduceMotion()) return undefined;
  if (setting === true) return activeSpec().motion.spring ?? undefined;
  return motion.springOf(setting);
}

function presetSpec(
  name: MotionPresetName,
  options:
    | { readonly side?: EnterSide; readonly distance?: number; readonly fromScale?: number }
    | undefined,
  exit: boolean,
): NshMotionSpec {
  const p = motion.preset(name);
  if (reduceMotion()) {
    return { duration: 0, keyframes: { opacity: [1, 1] } };
  }
  const distance = options?.distance ?? Math.abs(p.fromY);
  const fromScale = options?.fromScale ?? p.fromScale;
  const side = options?.side ?? (p.fromY < 0 ? "top" : "bottom");
  const away =
    options?.side !== undefined
      ? side === "top" || side === "left"
        ? distance
        : -distance
      : p.fromY !== 0
        ? p.fromY < 0
          ? -distance
          : distance
        : -distance;
  const axis = side === "top" || side === "bottom" ? "translateY" : "translateX";
  const frames = <T extends number>(from: T, to: number): [number, number] =>
    exit ? [to, from] : [from, to];
  const timing = exit ? motion[p.exitRole] : p.timing;
  return {
    duration: timing.duration,
    easing: exit
      ? EASINGS[EXIT_EASING[activeSpec().motion[p.exitRole].easing]]
      : timing.timingFunction,
    ...(!exit && p.spring ? { spring: p.spring } : {}),
    keyframes: {
      opacity: frames(0, 1),
      ...(fromScale === 1 ? {} : { scale: frames(fromScale, 1) }),
      ...(away === 0 ? {} : { [axis]: frames(away, 0) }),
    },
  };
}

export const motion = {
  instant: motionRole(() => activeSpec().motion.instant),
  fast: motionRole(() => activeSpec().motion.fast),
  base: motionRole(() => activeSpec().motion.base),
  slow: motionRole(() => activeSpec().motion.slow),
  slower: motionRole(() => activeSpec().motion.slower),
  pressTiming: motionRole(
    () => activeSpec().motion.presets.press?.timing ?? activeSpec().motion.instant,
  ),
  spin: motionRole(() => activeSpec().motion.presets.spin),
  pulse: motionRole(() => activeSpec().motion.presets.pulse),
  sweep: motionRole(() => activeSpec().motion.presets.sweep),
  shake: motionRole(() => activeSpec().motion.presets.shake),
  get spring(): MotionSpringSpec | undefined {
    return activeSpec().motion.spring ?? undefined;
  },
  springOf(role?: SpringRole): MotionSpringSpec | undefined {
    const spec = activeSpec().motion;
    const roleSpring = role ? spec.springs?.[role] : undefined;
    if (roleSpring) return roleSpring;
    return spec.spring ?? undefined;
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
      exitRole: exitRole(p.timing),
      timing: motion[p.timing],
      spring: resolveSpringSetting(p.spring),
    };
  },
  enterSpec(
    name: MotionPresetName,
    options?: {
      readonly side?: EnterSide;
      readonly distance?: number;
      readonly fromScale?: number;
    },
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
  get themeSwitch(): {
    readonly kind: ThemeSwitchKind;
    readonly duration: number;
    readonly shader: string | null;
  } {
    if (reduceMotion()) return { kind: "none", duration: 0, shader: null };
    const sw = activeSpec().motion.presets.themeSwitch;
    return {
      kind: sw.kind,
      duration: sw.duration,
      shader: resolveTransitionShader(sw.kind),
    };
  },
  presetTransition(name: MotionPresetName, properties: string, exit = false): ViewStyle {
    if (reduceMotion()) return { transitionProperty: "none" };
    const preset = motion.preset(name);
    if (exit) {
      const timing = activeSpec().motion[preset.exitRole];
      const [x1, y1, x2, y2] = EASING_BEZIERS[EXIT_EASING[timing.easing]];
      return {
        transitionProperty: properties,
        transitionDuration: timing.duration,
        transitionTimingFunction: `cubic-bezier(${x1}, ${y1}, ${x2}, ${y2})`,
      };
    }
    return motion.transition(properties, preset.role, preset.spring);
  },
  transition(
    properties: string,
    role: MotionTimingRole | "press" = "instant",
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
      const spec =
        role === "press"
          ? (activeSpec().motion.presets.press?.timing ?? activeSpec().motion.instant)
          : activeSpec().motion[role];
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
  config: Timing & { readonly spring?: MotionSpringSpec } = motion.base,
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
