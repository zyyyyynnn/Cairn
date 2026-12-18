// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, TextProps, TextStyle, ViewStyle } from "nsh";
import {
  cleanup,
  createAnimatedValue,
  effect,
  reduceMotion,
  ScreenTransition,
  shadersAvailable,
  signal,
  split,
  Text,
  untracked,
  View,
} from "nsh";

import {
  animate as animateValue,
  colors,
  motion as themeMotion,
  press,
  terminal,
  type MotionSpringSpec,
  type Timing,
} from "./theme";
import { type Live, read } from "./utils";

export const motionScale = {
  grow: 0.5,
  pop: 0.9,
  swap: 0.86,
  swell: 1.08,
} as const;

export const motionRise = {
  mount: 6,
  roll: 10,
} as const;

export function cssMotion(
  m: Timing,
  spring?: MotionSpringSpec,
): {
  transitionProperty?: ViewStyle["transitionProperty"];
  transitionDuration?: number;
  transitionTimingFunction?: ViewStyle["transitionTimingFunction"];
} {
  if (reduceMotion()) return { transitionProperty: "none", transitionDuration: 0 };
  if (spring) {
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

export function presetFrameStyles(
  name: Parameters<typeof themeMotion.preset>[0],
  options?: {
    readonly side?: "top" | "bottom" | "left" | "right";
    readonly distance?: number;
    readonly fromScale?: number;
  },
): { style: ViewStyle; starting?: ViewStyle; ending?: ViewStyle } {
  if (terminal || reduceMotion()) return { style: {} };
  const preset = themeMotion.preset(name);
  const enter = themeMotion.enterSpec(name, options);
  const exit = themeMotion.exitSpec(
    name,
    options ? { side: options.side, distance: options.distance } : undefined,
  );
  const enterFrames = enter.keyframes;
  const exitFrames = exit.keyframes;
  if (!enterFrames || !exitFrames || Array.isArray(enterFrames) || Array.isArray(exitFrames)) {
    return { style: {} };
  }
  const num = (value: unknown): number | undefined => {
    if (typeof value === "number") return value;
    if (typeof value === "string") return Number(value);
    return undefined;
  };
  const frame = (frames: typeof enterFrames, at: 0 | 1): ViewStyle => {
    const transform: NonNullable<ViewStyle["transform"]> = [];
    const scale = num(frames.scale?.[at]);
    const translateX = num(frames.translateX?.[at]);
    const translateY = num(frames.translateY?.[at]);
    if (scale !== undefined) transform.push({ scale });
    if (translateX !== undefined) transform.push({ translateX });
    if (translateY !== undefined) transform.push({ translateY });
    const opacity = num(frames.opacity?.[at]);
    return {
      ...(opacity !== undefined ? { opacity } : {}),
      ...(transform.length > 0 ? { transform } : {}),
      ...(preset.fromBlur > 0 ? { filter: `blur(${preset.fromBlur}px)` } : {}),
    };
  };
  const properties = preset.fromBlur > 0 ? "opacity, transform, filter" : "opacity, transform";
  return {
    style: themeMotion.presetTransition(name, properties),
    starting: frame(enterFrames, 0),
    ending: {
      ...frame(exitFrames, 1),
      ...themeMotion.presetTransition(name, properties, true),
    },
  };
}

export type MotionProperty = "colors" | "opacity" | "transform" | "shadow";

export function motionClass(
  property: MotionProperty | readonly MotionProperty[],
  timing: Timing = themeMotion.instant,
): string {
  const groups = typeof property === "string" ? [property] : property;
  const utility = groups.length === 1 ? `transition-${groups[0]}` : "transition";
  const curve = timing.timingFunction;
  const ease = Array.isArray(curve) ? `ease-[cubic-bezier(${curve.join(",")})]` : "ease-out";
  return `${utility} duration-[${timing.duration}ms] ${ease} motion-reduce:transition-none`;
}

export function loopMotionStyle(name: "spin" | "pulse"): ViewStyle {
  if (reduceMotion()) return {};
  const timing = name === "spin" ? themeMotion.spin : themeMotion.pulse;
  return {
    animationName: name,
    animationDuration: timing.duration,
    animationTimingFunction: timing.cssTimingFunction ?? "linear",
    animationIterationCount: "infinite",
  };
}

export function pressTransition(also?: string): ViewStyle {
  const spring = themeMotion.pressSpring;
  return {
    transitionProperty: also ? `${also}, transform` : "transform",
    ...cssMotion(themeMotion.pressTiming, spring && !reduceMotion() ? spring : undefined),
  };
}

export function buttonStateTransition(): ViewStyle {
  return pressTransition("background-color, border-color, box-shadow, opacity");
}

interface PressSinkOptions {
  readonly scale?: Live<number | undefined>;
  readonly compact?: boolean;
  readonly also?: string;
}

export function pressSink(o?: PressSinkOptions): {
  readonly activeStyle: ViewStyle;
  readonly transition: ViewStyle;
} {
  return {
    get activeStyle(): ViewStyle {
      if (reduceMotion() || press.scale >= 1) return {};
      const sink =
        o?.scale !== undefined
          ? (read(o.scale) ?? press.scale)
          : o?.compact
            ? press.compactScale
            : press.scale;
      return { transform: [{ scale: sink }] };
    },
    get transition(): ViewStyle {
      return pressTransition(o?.also);
    },
  };
}

export function compactSinkClass(state: "active" | "group-active" = "active"): string {
  if (press.scale >= 1) return "";
  return `${state}:scale-[${press.compactScale}]`;
}

export function createRejectShake(tick: () => number | undefined): {
  style: () => ViewStyle | null;
  playing: () => boolean;
  plays: () => number;
} {
  const offset = createAnimatedValue(0);
  const shaking = signal(false);
  const played = signal(0);
  let seen: number | undefined;
  let ready = false;
  let generation = 0;
  const weights = [0.1, 0.2, 0.2, 0.2, 0.2, 0.1] as const;
  async function run(gen: number) {
    const timing = themeMotion.shake;
    const current = (await offset.stop()).value;
    if (gen !== generation) return;
    const targets = current > 0 ? [8, -8, 8, -8, 4, 0] : [-8, 8, -8, 8, -4, 0];
    for (let i = 0; i < targets.length; i++) {
      const result = await animateValue(offset, targets[i], {
        duration: timing.duration * weights[i],
        timingFunction: timing.timingFunction,
        cssTimingFunction: timing.cssTimingFunction,
      });
      if (!result.finished || gen !== generation) return;
    }
    if (gen === generation) shaking.set(false);
  }
  effect(() => {
    const next = tick();
    if (!ready) {
      ready = true;
      seen = next;
      return;
    }
    if (next === undefined || next === seen) {
      seen = next;
      return;
    }
    seen = next;
    if (reduceMotion()) return;
    const current = ++generation;
    shaking.set(true);
    played.update((count) => count + 1);
    void run(current);
  });
  return {
    style: () => (shaking() ? { transform: [{ translateX: offset }] } : null),
    playing: () => shaking(),
    plays: () => played(),
  };
}

export function Roll(
  props: Omit<TextProps, "children"> & {
    value: number;
    style?: StyleProp<TextStyle>;
    children: string;
  },
) {
  const [, rest] = split(props, ["value", "style", "children"]);
  const offset = createAnimatedValue(0);
  const opacity = createAnimatedValue(1);
  const shown = signal(props.value);
  let active = false;
  let generation = 0;
  effect(() => {
    const next = props.value;
    const at = shown();
    if (next === at) return;
    shown.set(next);
    if (reduceMotion()) {
      generation++;
      active = false;
      offset.set(0);
      opacity.set(1);
      return;
    }
    if (!active) {
      const away = next > at ? motionRise.roll : -motionRise.roll;
      offset.set(away);
      opacity.set(0);
    }
    const mine = ++generation;
    active = true;
    const timing = themeMotion.fast;
    void Promise.all([animateValue(offset, 0, timing), animateValue(opacity, 1, timing)]).then(
      (results) => {
        if (mine === generation && results.every((result) => result.finished)) active = false;
      },
    );
  });
  return (
    <Text
      {...rest}
      style={[
        { color: colors.foreground },
        props.style ?? null,
        { transform: [{ translateY: offset }], opacity },
      ]}
    >
      {props.children}
    </Text>
  );
}

export function Swap(props: {
  value: string | number | boolean | null;
  items: Readonly<Record<string, JSX.Element | null>>;
  timing?: Timing;
  fromScale?: number;
  style?: StyleProp<ViewStyle>;
  testID?: string;
}) {
  const key = () => (props.value === null ? "null" : String(props.value));
  const timing = props.timing ?? themeMotion.fast;
  const progress = createAnimatedValue(1);
  const shown = signal(key());
  const outgoing = signal<string | undefined>(undefined);
  let seen = key();
  let active = false;
  let generation = 0;
  cleanup(() => {
    void progress.stop();
  });
  effect(() => {
    const next = key();
    if (next === seen) return;
    const previous = shown();
    seen = next;
    if (next === previous) return;
    if (terminal || reduceMotion()) {
      generation++;
      active = false;
      progress.set(1);
      outgoing.set(undefined);
      shown.set(next);
      return;
    }
    if (!active) progress.set(0);
    active = true;
    outgoing.set(previous);
    shown.set(next);
    const mine = ++generation;
    void animateValue(progress, 1, timing).then((result) => {
      if (mine === generation && result.finished) {
        active = false;
        outgoing.set(undefined);
      }
    });
  });
  const dip = props.fromScale ?? motionScale.swap;
  const outOpacity = progress.interpolate({ inputRange: [0, 1], outputRange: [1, 0] });
  const inOpacity = progress;
  const outScale = progress.interpolate({ inputRange: [0, 1], outputRange: [1, dip] });
  const inScale = progress.interpolate({ inputRange: [0, 1], outputRange: [dip, 1] });
  const layer: ViewStyle = { gridColumnStart: 1, gridRowStart: 1 };
  return (
    <View
      testID={props.testID}
      style={[
        { display: "grid", alignItems: "center", justifyContent: "center" },
        props.style ?? null,
      ]}
    >
      <If when={outgoing() !== undefined}>
        <View
          testID={props.testID ? `${props.testID}-out` : undefined}
          style={[{ ...layer, opacity: outOpacity, transform: [{ scale: outScale }] }]}
        >
          {() => (outgoing() === undefined ? null : (props.items[outgoing()!] ?? null))}
        </View>
      </If>
      <View
        testID={props.testID ? `${props.testID}-in` : undefined}
        style={[{ ...layer, opacity: inOpacity, transform: [{ scale: inScale }] }]}
      >
        {() => props.items[key()] ?? null}
      </View>
    </View>
  );
}

export function mountEnter(o?: {
  readonly offsetY?: number;
  readonly timing?: Timing;
  readonly enabled?: () => boolean;
}): () => ViewStyle | null {
  const run = !terminal && !reduceMotion() && untracked(() => o?.enabled?.() ?? true);
  if (!run) return () => null;
  const opacity = createAnimatedValue(0);
  const offsetY = createAnimatedValue(o?.offsetY ?? motionRise.mount);
  const timing = o?.timing ?? themeMotion.base;
  cleanup(() => {
    void opacity.stop();
    void offsetY.stop();
  });
  effect(() => {
    untracked(() => {
      void Promise.all([animateValue(opacity, 1, timing), animateValue(offsetY, 0, timing)]);
    });
  });
  return () => ({ opacity, transform: [{ translateY: offsetY }] });
}

export interface ThemeTransitionProps {
  readonly value: string | number | boolean;
  readonly duration?: number;
}

export function ThemeTransition(props: ThemeTransitionProps) {
  return (
    <>
      {() => {
        const sw = themeMotion.themeSwitch;
        if (sw.kind === "none" || terminal) return null;
        if (sw.shader && shadersAvailable()) {
          return (
            <ScreenTransition
              value={props.value}
              source={sw.shader}
              duration={props.duration ?? sw.duration}
              fallback="fade"
            />
          );
        }
        return (
          <ScreenTransition
            value={props.value}
            duration={props.duration ?? sw.duration}
            fallback="fade"
          />
        );
      }}
    </>
  );
}
