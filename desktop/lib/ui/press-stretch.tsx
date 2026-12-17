// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { AnimatedValue, JSX, MouseEvent, StyleProp, ViewProps, ViewRef, ViewStyle } from "nsh";
import { createAnimatedValue, reduceMotion, View } from "nsh";

import { motion, press, terminal } from "./theme";
import { createMeasure, type Measure } from "./measure";
import { type Live, read } from "./utils";

interface PressStretchOptions {
  readonly compact?: boolean;
  readonly sink?: Live<number | undefined>;
}

interface PressStretch {
  readonly on: boolean;
  readonly down: () => void;
  readonly up: () => void;
  readonly surfaceStyle: ViewStyle;
  readonly contentStyle: ViewStyle;
  readonly pointerProps: Pick<ViewProps, "onMouseMove" | "onMouseUp">;
  readonly attach: (view: ViewRef | null) => void;
}

export function pressStretchOwnsPress(): boolean {
  return !terminal && !reduceMotion() && (press.stretch !== 0 || press.follow !== 0);
}

export function withoutPressTransform(style: ViewStyle | undefined): ViewStyle | undefined {
  if (!style || style.transform === undefined) return style;
  const next = { ...style };
  delete next.transform;
  return next;
}

export function pressStretch(o?: PressStretchOptions): PressStretch {
  const makeValues = () => ({
    travelX: createAnimatedValue(0),
    travelY: createAnimatedValue(0),
    scaleX: createAnimatedValue(1),
    scaleY: createAnimatedValue(1),
    inverseX: createAnimatedValue(1),
    inverseY: createAnimatedValue(1),
  });
  type Values = ReturnType<typeof makeValues>;
  let values: Values | null = null;
  const ensure = (): Values => (values ??= makeValues());
  let view: ViewRef | null = null;
  let pressed = false;
  let measured = false;
  let pointer: { x: number; y: number } | null = null;
  let middle = { x: 0, y: 0 };
  let reach = 0;
  let epoch = 0;
  let geometry: Measure | null = null;

  const sink = () => {
    const own = read(o?.sink);
    if (own !== undefined) return own;
    return o?.compact ? press.compactScale : press.scale;
  };

  const lift = () => (press.scale !== 1 ? press.translateY : 0);

  const spring = () => motion.pressSpring ?? motion.spring;

  const animateTo = (value: AnimatedValue, target: number) => {
    const physics = reduceMotion() ? undefined : spring();
    if (physics) void value.spring(target, physics);
    else value.set(target);
  };

  const baseSink = () => Math.max(sink(), 0.01);

  const apply = () => {
    if (!pressed || !measured || !values) return;
    const at = pointer;
    if (!at) return;
    const v = values;
    const dx = at.x - middle.x;
    const dy = at.y - middle.y;
    const d = Math.hypot(dx, dy);
    const share = d === 0 ? 0 : d / (d + Math.max(reach, 1));
    const ux = d === 0 ? 0 : dx / d;
    const uy = d === 0 ? 0 : dy / d;
    const base = baseSink();
    const stretch = press.stretch;
    const follow = press.follow;
    const alongX = 1 + stretch * Math.abs(ux) * share;
    const alongY = 1 + stretch * Math.abs(uy) * share;
    const nextX = (base * alongX) / Math.sqrt(alongY);
    const nextY = (base * alongY) / Math.sqrt(alongX);
    v.travelX.set(ux * follow * share);
    v.travelY.set(uy * follow * share + lift());
    v.scaleX.set(nextX);
    v.scaleY.set(nextY);
    v.inverseX.set(1 / nextX);
    v.inverseY.set(1 / nextY);
  };

  const measure = (then: () => void) => {
    const current = epoch;
    if (!view) return;
    const box = (geometry ??= createMeasure());
    void box.measure(view).then((bounds) => {
      if (current !== epoch || !bounds) return;
      middle = {
        x: (bounds.pagePosition?.x ?? 0) + bounds.width / 2,
        y: (bounds.pagePosition?.y ?? 0) + bounds.height / 2,
      };
      reach = Math.min(bounds.width, bounds.height) / 2;
      measured = true;
      then();
    });
  };

  const at = (x: number, y: number) => {
    pointer = { x, y };
    apply();
  };

  const on = pressStretchOwnsPress;

  const down = () => {
    if (pressed) return;
    if (!on()) return;
    pressed = true;
    measured = false;
    epoch += 1;
    const v = ensure();
    const base = baseSink();
    v.travelX.set(0);
    v.travelY.set(lift());
    animateTo(v.scaleX, base);
    animateTo(v.scaleY, base);
    animateTo(v.inverseX, 1 / base);
    animateTo(v.inverseY, 1 / base);
    measure(apply);
  };

  const up = () => {
    pointer = null;
    if (!pressed) return;
    pressed = false;
    measured = false;
    epoch += 1;
    const v = values;
    if (!v) return;
    animateTo(v.travelX, 0);
    animateTo(v.travelY, 0);
    animateTo(v.scaleX, 1);
    animateTo(v.scaleY, 1);
    animateTo(v.inverseX, 1);
    animateTo(v.inverseY, 1);
  };

  return {
    get on() {
      return on();
    },
    down,
    up,
    get surfaceStyle(): ViewStyle {
      const v = values;
      if (!on() || !v) return {};
      return {
        transform: [
          { translateX: v.travelX },
          { translateY: v.travelY },
          { scaleX: v.scaleX },
          { scaleY: v.scaleY },
        ],
        transitionProperty: "background-color, border-color, box-shadow, opacity",
      };
    },
    get contentStyle(): ViewStyle {
      const v = values;
      if (!on() || !v) return {};
      return { transform: [{ scaleX: v.inverseX }, { scaleY: v.inverseY }] };
    },
    get pointerProps() {
      return {
        onMouseMove: (e: MouseEvent) => {
          if (!on() || e.pressedButton === null) return;
          at(e.pagePosition.x, e.pagePosition.y);
        },
        onMouseUp: up,
      };
    },
    attach(next) {
      view = next;
    },
  };
}

function pressStretchHost(
  stretch: PressStretch,
  props: Pick<ViewProps, "ref" | "onMouseMove" | "onMouseUp">,
): Pick<ViewProps, "ref" | "onMouseMove" | "onMouseUp"> {
  return {
    ref: (view) => {
      stretch.attach(view);
      if (typeof props.ref === "function") props.ref(view);
    },
    onMouseMove: (e: MouseEvent) => {
      stretch.pointerProps.onMouseMove?.(e);
      props.onMouseMove?.(e);
    },
    onMouseUp: (e: MouseEvent) => {
      stretch.pointerProps.onMouseUp?.(e);
      props.onMouseUp?.(e);
    },
  };
}

export interface PressStretchLook {
  readonly style: ViewStyle;
  readonly hoverStyle?: ViewStyle;
  readonly activeStyle?: ViewStyle;
  readonly focusVisibleStyle?: ViewStyle;
  readonly disabledClass?: string;
  readonly hitSlop?: ViewProps["hitSlop"];
}

type PressStretchControlProps = Pick<
  ViewProps,
  | "ref"
  | "onMouseMove"
  | "onMouseUp"
  | "hitSlop"
  | "style"
  | "hoverStyle"
  | "activeStyle"
  | "focusVisibleStyle"
> & {
  readonly disabled?: boolean;
  readonly disabledStyle?: StyleProp<ViewStyle>;
  readonly onPressDown?: () => void;
  readonly onPressUp?: () => void;
};

interface PressStretchControlOptions {
  readonly pressable?: () => boolean;
  readonly pressing?: (on: boolean) => void;
}

export function pressStretchControl(
  stretch: PressStretch,
  props: PressStretchControlProps,
  look: PressStretchLook,
  o?: PressStretchControlOptions,
) {
  return {
    ...pressStretchHost(stretch, props),
    onPressDown: () => {
      if (!props.disabled && (o?.pressable?.() ?? true)) {
        o?.pressing?.(true);
        stretch.down();
      }
      props.onPressDown?.();
    },
    onPressUp: () => {
      o?.pressing?.(false);
      stretch.up();
      props.onPressUp?.();
    },
    get hitSlop() {
      return props.hitSlop ?? look.hitSlop;
    },
    get style() {
      return [look.style, props.style ?? null, stretch.surfaceStyle];
    },
    get hoverStyle() {
      return [look.hoverStyle ?? null, props.hoverStyle ?? null];
    },
    get activeStyle() {
      return props.disabled ? null : [look.activeStyle ?? null, props.activeStyle ?? null];
    },
    get focusVisibleStyle() {
      return [look.focusVisibleStyle ?? null, props.focusVisibleStyle ?? null];
    },
    get disabledStyle() {
      return props.disabledStyle ?? null;
    },
  };
}

const CONTENT_LAYOUT = [
  "flexDirection",
  "flexWrap",
  "alignItems",
  "justifyContent",
  "alignContent",
  "gap",
  "rowGap",
  "columnGap",
] as const;

function hostLayout(
  style: StyleProp<ViewStyle>,
  base: ViewStyle | undefined,
  hostClass: string | undefined,
): ViewStyle {
  const layout: Record<string, unknown> = { alignSelf: "stretch" };
  let direction = base?.flexDirection;
  let sized = false;
  const visit = (part: StyleProp<ViewStyle>) => {
    if (Array.isArray(part)) for (const item of part) visit(item as StyleProp<ViewStyle>);
    else if (part && typeof part === "object") {
      const s = part as ViewStyle;
      for (const key of CONTENT_LAYOUT) if (key in s) layout[key] = s[key];
      if (s.flexDirection) direction = s.flexDirection;
      for (const key of MAIN_SIZE) if (s[key] != null) sized = true;
    }
  };
  visit(style);
  for (const name of hostClass?.split(/\s+/) ?? []) {
    const flow = /^flex-(row|col)/.exec(name);
    if (flow) direction = flow[1] === "row" ? "row" : "column";
    if (MAIN_SIZE_CLASS.test(name)) sized = true;
  }
  if (direction === "row" || direction === "row-reverse" || sized) layout.flexGrow = 1;
  return layout as ViewStyle;
}

const MAIN_SIZE = ["height", "minHeight", "flex", "flexGrow", "flexBasis"] as const;

const MAIN_SIZE_CLASS = /^(h-|min-h-|size-|flex-1$|flex-auto$|grow|basis-)/;

const CONTENT_LAYOUT_CLASS =
  /^(flex-(row|col)(-reverse)?|flex-(wrap|nowrap|wrap-reverse)|items-|justify-|content-|gap-)/;

function hostLayoutClass(value: string | undefined): string | undefined {
  const layout = value?.split(/\s+/).filter((name) => CONTENT_LAYOUT_CLASS.test(name));
  return layout?.length ? layout.join(" ") : undefined;
}

export function PressStretchContent(props: {
  stretch: PressStretch;
  layout?: ViewStyle;
  layoutClass?: string;
  host?: StyleProp<ViewStyle>;
  hostClass?: string;
  children?: JSX.Element;
}) {
  // children-lint: the same child is drawn inside the counter-scale or bare, re-read when it changes.
  const readContent = () => props.children;
  const classes = () =>
    [props.layoutClass, hostLayoutClass(props.hostClass)].filter(Boolean).join(" ") || undefined;
  return terminal ? (
    <>{readContent()}</>
  ) : (
    <View
      class={classes()}
      style={[
        props.layout ?? null,
        hostLayout(props.host, props.layout, props.hostClass),
        props.stretch.contentStyle,
      ]}
    >
      {readContent()}
    </View>
  );
}
