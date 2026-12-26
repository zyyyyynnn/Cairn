// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, TextStyle, ViewStyle } from "nsh";
import {
  cleanup,
  computed,
  createAnimatedValue,
  effect,
  reduceMotion,
  signal,
  split,
  token,
  View,
} from "nsh";
import { Button as BaseButton, type ButtonProps as BaseButtonProps } from "nsh/base";

import {
  alpha,
  animate,
  buttonCorner,
  colors,
  control,
  controlHeight,
  feedback,
  font,
  iconSize,
  motion,
  rounded,
  stroke,
  surface,
  surfaceHasEdgeLine,
  terminal,
  TERMINAL_COLUMN,
} from "../../lib/ui/theme";
import type { AnyColorKey } from "../../lib/ui/theme";
import { disabledFaceClass } from "../../lib/ui/feedback";
import { Icon, IconLabel, type IconSource } from "../../lib/ui/icons";
import { inkClass, joinClass, lookClasses, tintClass, weightClass } from "../../lib/ui/look";
import { buttonStateTransition, motionScale, Swap } from "../../lib/ui/motion";
import {
  type PressStretchLook,
  PressStretchContent,
  pressStretch,
  pressStretchControl,
  pressStretchOwnsPress,
  withoutPressTransform,
} from "../../lib/ui/press-stretch";
import { AsText, type Live, pointer, read } from "../../lib/ui/utils";
import { Spinner } from "./spinner";

export type ButtonProps = Omit<
  BaseButtonProps,
  "children" | "busy" | "selected" | "selectedStyle" | "onPress"
> & {
  onPress?: () => unknown;
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: IconSource;
  pending?: boolean;
  children?: string | JSX.Element;
};

export function Button(props: ButtonProps) {
  const [, rest] = split(props, [
    ...STYLE_KEYS,
    "variant",
    "size",
    "icon",
    "pending",
    "children",
    "onPress",
    "onPressDown",
    "onPressUp",
  ]);
  const variant = () => props.variant ?? "default";
  const trigger = props.expanded != null;
  const isOpen = () => trigger && Boolean(props.expanded);
  const pressing = signal(false);
  const tracker = usePressTracker();
  const pending = () => props.pending ?? tracker.active();
  const stretch = pressStretch();
  const options: ButtonLookOptions = {
    size: () => props.size,
    disabled: () => props.disabled,
    pending,
    pressed: pressing,
    expanded: () => isOpen(),
  };
  const look = buttonLook(variant, options);
  const glyph = buttonGlyph(variant, options);
  const grow = growOn(() => (pending() ? "pending" : props.icon));
  const hidden = (): ViewStyle | undefined => (pending() ? { opacity: 0 } : undefined);
  const hasIcon = () => !!props.icon && !terminal;
  const content = (
    <>
      <If when={hasIcon()}>
        <Swap
          value={pending() ? "pending" : "idle"}
          items={{
            idle: <Icon icon={props.icon!} {...glyph} class={tintClass(props.class)} />,
            pending: <Spinner diameter={glyph.size} tint={glyph.tint} />,
          }}
        />
      </If>
      <AsText style={[buttonLabel(options), hidden()]}>{props.children}</AsText>
      <If when={pending() && !hasIcon()}>
        <View style={BUTTON_INDICATOR}>
          <View style={grow}>
            <Spinner diameter={glyph.size} tint={glyph.tint} />
          </View>
        </View>
      </If>
    </>
  );
  return (
    <BaseButton
      {...rest}
      {...pressStretchControl(stretch, props, look, {
        pressable: () => !pending(),
        pressing: (on) => pressing.set(on),
      })}
      class={joinClass(look.class, props.class)}
      busy={pending()}
      onPress={() => !pending() && tracker.run(props.onPress)}
    >
      <PressStretchContent
        stretch={stretch}
        layout={BUTTON_CONTENT}
        host={[look.style, props.style ?? null]}
        hostClass={props.class}
      >
        {content}
      </PressStretchContent>
    </BaseButton>
  );
}

export type IconButtonProps = Omit<
  BaseButtonProps,
  "children" | "accessibilityLabel" | "busy" | "selected" | "selectedStyle" | "onPress"
> & {
  onPress?: () => unknown;
  variant?: IconButtonVariant;
  size?: IconButtonSize;
  accessibilityLabel: string;
  icon?: IconSource;
  pending?: boolean;
  children?: JSX.Element;
};

export function IconButton(props: IconButtonProps) {
  const [, rest] = split(props, [
    ...STYLE_KEYS,
    "variant",
    "size",
    "icon",
    "pending",
    "children",
    "onPress",
    "onPressDown",
    "onPressUp",
  ]);
  const tracker = usePressTracker();
  const pending = () => props.pending ?? tracker.active();
  const options: IconButtonLookOptions = {
    variant: () => props.variant,
    size: () => props.size,
    disabled: () => props.disabled,
    pending,
  };
  const look = iconButtonLook(options);
  const glyph = iconButtonGlyph(options);
  return stretchButton(props, rest, look, glyph, pending, tracker);
}

type PopupTrigger = Omit<ButtonProps, "children" | "size"> & {
  size?: ButtonSize;
  children?: string | JSX.Element;
};

export function popupTriggerButton(props: PopupTrigger, open: () => boolean) {
  // children-lint: a string label and its kind; the host and name are re-read when it changes.
  const readKids = () => props.children;
  const button = props as Omit<PopupTrigger, "children"> & { children?: string | JSX.Element };
  const size = () => props.size ?? "default";
  const side = () => iconButtonDimensions({ size }).side;
  return (
    <If
      when={props.icon != null && readKids() == null}
      else={
        <If when={typeof readKids() === "string"} else={readKids() ?? <View />}>
          <Button
            {...button}
            variant={props.variant ?? "secondary"}
            expanded={open()}
            hasPopup={props.hasPopup ?? true}
          />
        </If>
      }
    >
      <Button
        {...button}
        variant={props.variant ?? "secondary"}
        size={size()}
        accessibilityLabel={props.accessibilityLabel}
        expanded={open()}
        hasPopup={props.hasPopup ?? true}
        style={[{ width: side(), paddingHorizontal: 0 }, props.style ?? null]}
      />
    </If>
  );
}

export type ButtonVariant = "default" | "secondary" | "outline" | "ghost" | "destructive";

export type ButtonSize = "sm" | "default" | "lg";

export interface ButtonLookOptions {
  size?: Live<ButtonSize | undefined>;
  disabled?: Live<boolean | undefined>;
  pending?: Live<boolean | undefined>;
  pressed?: Live<boolean | undefined>;
  expanded?: Live<boolean | undefined>;
  style?: Live<ViewStyle | undefined>;
}

export interface ButtonDimensions {
  height: number;
  font: number;
  icon: number;
  pad: number;
}

const BUTTON_INDICATOR: ViewStyle = {
  position: "absolute",
  top: 0,
  bottom: 0,
  start: 0,
  end: 0,
  alignItems: "center",
  justifyContent: "center",
};

const ICON_CHILD: ViewStyle = {
  alignItems: "center",
  justifyContent: "center",
};

const BUTTON_CONTENT: ViewStyle = {
  flexDirection: "row",
  alignItems: "center",
  justifyContent: "center",
  gap: pointer ? 6 : 8,
};

const ICON_CONTENT: ViewStyle = { alignItems: "center", justifyContent: "center" };

const buttonSizes: Record<ButtonSize, ButtonDimensions> = {
  sm: {
    get height() {
      return controlHeight.sm;
    },
    font: pointer ? 12 : 14,
    get icon() {
      return iconSize.sm;
    },
    pad: pointer ? 8 : 12,
  },
  default: {
    get height() {
      return controlHeight.md;
    },
    font: pointer ? 13 : 15,
    get icon() {
      return iconSize.md;
    },
    pad: pointer ? 12 : 16,
  },
  lg: {
    get height() {
      return controlHeight.lg;
    },
    font: pointer ? 14 : 17,
    get icon() {
      return iconSize.lg;
    },
    pad: pointer ? 16 : 20,
  },
};

export function buttonLook(variant: Live<ButtonVariant> = "secondary", o?: ButtonLookOptions) {
  return lookAsClasses(
    buttonStyles(variant, o),
    () => read(o?.style),
    () => buttonClasses(variant, o),
  );
}

function buttonClasses(
  variant: Live<ButtonVariant>,
  o?: ButtonLookOptions,
): (string | undefined)[] {
  const weight = weightClass(font.weight("label"));
  const v = read(variant) ?? "secondary";
  const open = openFill(o, v);
  if (read(o?.disabled)) return [inkClass(feedback.disabled.ink), weight, open];
  return [
    inkClass(buttonInkAt(v, "rest")),
    inkClass(buttonInkAt(v, "active"), "active"),
    weight,
    open,
  ];
}

function openFill(o: ButtonLookOptions | undefined, variant: ButtonVariant | undefined) {
  if (read(o?.disabled) || read(o?.pending) || !read(o?.expanded)) {
    return undefined;
  }
  if (variant !== "outline" && variant !== "ghost" && variant !== "secondary") return undefined;
  return lookClasses(hoverFill(variant), "aria-expanded").class || undefined;
}

function buttonStyles(variant: Live<ButtonVariant> = "secondary", o?: ButtonLookOptions) {
  const v = () => read(variant) ?? "secondary";
  const idle = () => !!read(o?.disabled) || !!read(o?.pending);
  return {
    get style(): ViewStyle {
      const dims = dimensions(o);
      const variant = v();
      return {
        minHeight: dims.height,
        paddingHorizontal: terminal ? TERMINAL_COLUMN : dims.pad,
        ...rounded(buttonCorner(read(o?.size) ?? "default")),
        borderWidth: stroke.control,
        ...BUTTON_CONTENT,
        ...restFace(variant),
        ...buttonStateTransition(),
      };
    },
    get hoverStyle(): ViewStyle | undefined {
      if (idle()) return undefined;
      return hoverFill(v());
    },
    get activeStyle(): ViewStyle | undefined {
      if (idle()) return undefined;
      const variant = v();
      const pressed =
        variant === "outline"
          ? outlinePress()
          : (() => {
              const intent = filled(variant)
                ? "primary"
                : variant === "destructive"
                  ? "destructive"
                  : "surface";
              const style = feedback.press(intent, { ink: buttonInk(variant) }).activeStyle;
              return intent === "surface" ? stateShade(style) : style;
            })();
      return pressStretchOwnsPress() ? withoutPressTransform(pressed) : pressed;
    },
    get focusVisibleStyle(): ViewStyle {
      const variant = v();
      const ink = variant === "destructive" ? colors.destructive
        : filled(variant) ? colors.primaryForeground : undefined;
      return feedback.focusRing({ ink });
    },
    get disabledClass(): string {
      return disabledFaceClass(disabledFace(v()));
    },
    get hitSlop(): number | undefined {
      return feedback.touchSlop(dimensions(o).height);
    },
  };
}

export function buttonLabel(o?: ButtonLookOptions): TextStyle {
  return {
    get fontSize() {
      return dimensions(o).font;
    },
  };
}

export function buttonGlyph(variant: Live<ButtonVariant> = "secondary", o?: ButtonLookOptions) {
  return {
    get size() {
      return dimensions(o).icon;
    },
    get tint() {
      return ink(variant, o);
    },
  };
}

export type IconButtonVariant = "ghost" | "secondary" | "outline" | "destructive";

export type IconButtonSize = "xs" | "sm" | "default" | "lg";

export interface IconButtonLookOptions {
  variant?: Live<IconButtonVariant | undefined>;
  size?: Live<IconButtonSize | undefined>;
  disabled?: Live<boolean | undefined>;
  pending?: Live<boolean | undefined>;
}

export function iconButtonLook(o: IconButtonLookOptions = {}) {
  return lookAsClasses(iconButtonStyles(o), undefined, () => iconButtonClasses(o));
}

function iconButtonClasses(o: IconButtonLookOptions): (string | undefined)[] {
  if (read(o.disabled)) return [inkClass(feedback.disabled.ink)];
  return [inkClass(iconButtonInk(o))];
}

function iconButtonInk(o: IconButtonLookOptions): string {
  const variant = read(o.variant);
  if (variant === "destructive") return colors.destructive;
  if (variant === "secondary") return control("button").secondary.ink;
  return variant === "outline" ? colors.foreground : colors.mutedForeground;
}

function iconButtonStyles(o: IconButtonLookOptions = {}) {
  const raised = () => read(o.variant) === "secondary";
  const outline = () => read(o.variant) === "outline";
  const destructive = () => read(o.variant) === "destructive";
  return {
    get style(): ViewStyle {
      const side = iconButtonDimensions(o).side;
      return {
        width: terminal ? undefined : side,
        height: terminal ? undefined : side,
        alignItems: "center",
        justifyContent: "center",
        ...rounded(iconButtonCorner(o)),
        borderWidth: stroke.control,
        ...(destructive()
          ? control("button").destructive.style
          : outline()
            ? outlineStyle()
            : { borderColor: "transparent", backgroundColor: ghostFill() }),
        ...(raised() ? secondaryStyle() : {}),
        ...buttonStateTransition(),
      };
    },
    get hoverStyle(): ViewStyle | undefined {
      if (read(o.disabled) || read(o.pending)) return undefined;
      if (feedback.hoverOverlay > 0) {
        return feedback.hoverStyle(
          destructive() ? "destructive" : raised() ? "primary-foreground" : "foreground",
        );
      }
      if (destructive()) {
        return feedback.hoverOverlay > 0
          ? feedback.hoverStyle("destructive")
          : { backgroundColor: alpha(colors.destructive, feedback.hoverDestructiveTint) };
      }
      return raised() || (outline() && control("button").outline.face)
        ? secondaryHoverStyle()
        : feedback.hoverStyle();
    },
    get activeStyle(): ViewStyle | undefined {
      if (read(o.disabled) || read(o.pending)) return undefined;
      const intent = destructive()
        ? "destructive"
        : raised() || (outline() && control("button").outline.face)
          ? "surface"
          : outline()
            ? "outline"
            : "ghost";
      const pressed = feedback.press(intent, {
        compact: true,
        ink: destructive() ? "destructive" : raised() ? "primary-foreground" : "foreground",
        outlineBorder: control("button").outlineEdge,
      }).activeStyle;
      const style = intent === "surface" || intent === "outline" ? stateShade(pressed) : pressed;
      return pressStretchOwnsPress() ? withoutPressTransform(style) : style;
    },
    get focusVisibleStyle(): ViewStyle {
      return feedback.focusRing({
        ink: destructive() ? colors.destructive : undefined,
      });
    },
    get disabledClass(): string {
      const disabled = feedback.disabled;
      if (destructive()) return disabledFaceClass(disabledFace("destructive"));
      if (!disabled.replaceFace) return disabledFaceClass(null);
      if (raised() || (outline() && control("button").outline.face)) {
        return disabledFaceClass(replacedFace(disabled.style));
      }
      if (outline()) return disabledFaceClass(outlineStyle());
      return disabledFaceClass({
        borderColor: "transparent",
        backgroundColor: ghostFill(),
        boxShadow: "none",
      });
    },
    get hitSlop(): number | undefined {
      return feedback.touchSlop(iconButtonDimensions(o).side);
    },
  };
}

export function iconButtonGlyph(o: IconButtonLookOptions = {}) {
  return {
    get size() {
      return iconButtonDimensions(o).glyph;
    },
    get tint() {
      if (read(o.disabled)) {
        return feedback.disabled.ink;
      }
      return iconButtonInk(o);
    },
  };
}

const ghostFill = () => (terminal ? token("secondary") : "transparent");

function outlineStyle(): ViewStyle {
  const { face, edge } = control("button").outline;
  return { backgroundColor: face ?? ghostFill(), boxShadow: "none", ...edge };
}

function outlinePress() {
  return control("button").outline.face
    ? stateShade(feedback.press("surface").activeStyle)
    : stateShade(
        feedback.press("outline", { outlineBorder: control("button").outlineEdge }).activeStyle,
      );
}

function stateShade(style: ViewStyle): ViewStyle {
  if (style.boxShadow !== undefined) return style;
  if (!surfaceHasEdgeLine("raised")) return style;
  return { ...style, boxShadow: control("button").shadow };
}

function lookAsClasses(
  looks: LookStates,
  extra?: () => ViewStyle | null | undefined,
  classes?: () => (string | undefined)[],
) {
  const face = computed(() => lookClasses(looks.style));
  const hoverClass = computed(() => lookClasses(looks.hoverStyle, "hover"));
  const activeClass = computed(() => lookClasses(looks.activeStyle, "active"));
  const focusVisible = computed(() => lookClasses(looks.focusVisibleStyle));
  const focusVisibleClass = computed(() => lookClasses(looks.focusVisibleStyle, "focus-visible"));
  const disabledClass = computed(() => looks.disabledClass ?? "");
  return {
    get class(): string {
      return [
        face().class,
        ...(classes?.() ?? []),
        hoverClass().class,
        activeClass().class,
        focusVisibleClass().class,
        disabledClass(),
      ]
        .filter(Boolean)
        .join(" ");
    },
    get style(): ViewStyle {
      return { ...face().rest, ...extra?.() };
    },
    get hoverStyle(): ViewStyle | undefined {
      return hoverClass().rest;
    },
    get activeStyle(): ViewStyle | undefined {
      return activeClass().rest;
    },
    get focusVisibleStyle(): ViewStyle | undefined {
      return focusVisible().rest;
    },
    get hitSlop(): number | undefined {
      return looks.hitSlop as number | undefined;
    },
  };
}

function usePressTracker() {
  const active = signal(false);
  let runs = 0;
  let alive = true;
  cleanup(() => {
    alive = false;
  });
  return {
    active,
    run(handler: (() => unknown) | undefined) {
      const result = handler?.();
      if (!isThenable(result)) return;
      runs += 1;
      active.set(true);
      const finish = () => {
        runs -= 1;
        if (alive && runs === 0) active.set(false);
      };
      try {
        result.then(finish, finish);
      } catch (error) {
        finish();
        throw error;
      }
    },
  };
}

type PressTracker = ReturnType<typeof usePressTracker>;

const isThenable = (value: unknown): value is PromiseLike<unknown> =>
  value != null && typeof (value as { then?: unknown }).then === "function";

type LookStates = PressStretchLook;

const STYLE_KEYS = [
  "style",
  "hoverStyle",
  "activeStyle",
  "focusVisibleStyle",
  "disabledStyle",
  "hitSlop",
] as const;

type StretchButtonProps = Pick<
  IconButtonProps,
  | "class"
  | "disabled"
  | "icon"
  | "accessibilityLabel"
  | "children"
  | "hitSlop"
  | "style"
  | "hoverStyle"
  | "activeStyle"
  | "focusVisibleStyle"
  | "disabledStyle"
  | "pending"
  | "onPress"
  | "onPressDown"
  | "onPressUp"
  | "ref"
  | "onMouseMove"
  | "onMouseUp"
>;

type StretchButtonLook = Pick<
  ReturnType<typeof iconButtonLook>,
  "class" | "style" | "hoverStyle" | "activeStyle" | "focusVisibleStyle" | "hitSlop"
>;

type StretchButtonGlyph = Pick<ReturnType<typeof iconButtonGlyph>, "size" | "tint">;

function stretchButton(
  props: StretchButtonProps,
  rest: BaseButtonProps,
  look: StretchButtonLook,
  glyph: StretchButtonGlyph,
  pending: () => boolean,
  tracker: PressTracker,
): JSX.Element {
  const stretch = pressStretch({ compact: true });
  const grow = growOn(() => (pending() ? "pending" : props.icon));
  const kids = props.children;
  const hidden = (): ViewStyle | undefined => (pending() ? { opacity: 0 } : undefined);
  const content = (
    <>
      <If when={props.icon}>
        <Swap
          value={pending() ? "pending" : "idle"}
          items={{
            idle: (
              <IconLabel
                icon={props.icon!}
                label={props.accessibilityLabel}
                size={glyph.size}
                tint={glyph.tint}
                class={tintClass(props.class)}
              />
            ),
            pending: <Spinner diameter={glyph.size} tint={glyph.tint} />,
          }}
        />
      </If>
      <If when={kids != null}>
        <View style={[ICON_CHILD, hidden()]}>{kids}</View>
      </If>
      <If when={pending() && !props.icon}>
        <View style={BUTTON_INDICATOR}>
          <View style={grow}>
            <Spinner diameter={glyph.size} tint={glyph.tint} />
          </View>
        </View>
      </If>
    </>
  );
  return (
    <BaseButton
      {...rest}
      {...pressStretchControl(stretch, props, look, {
        pressable: () => !pending(),
      })}
      class={joinClass(look.class, props.class)}
      busy={pending()}
      onPress={() => !pending() && tracker.run(props.onPress)}
    >
      <PressStretchContent
        stretch={stretch}
        layout={ICON_CONTENT}
        host={[look.style, props.style ?? null]}
        hostClass={props.class}
      >
        {content}
      </PressStretchContent>
    </BaseButton>
  );
}

const dimensions = (o?: ButtonLookOptions) => buttonSizes[read(o?.size) ?? "default"];

const filled = (variant: ButtonVariant) => variant === "default";

const buttonInk = (variant: ButtonVariant): AnyColorKey =>
  filled(variant)
    ? "primary-foreground"
    : variant === "destructive"
      ? "destructive"
      : variant === "secondary" && control("button").secondary.face?.color === colors.secondary
        ? "secondary-foreground"
        : "foreground";

function secondaryStyle(): ViewStyle {
  return control("button").secondary.style;
}

function secondaryHoverStyle(): ViewStyle {
  return stateShade(feedback.hoverSurface());
}

function hoverFill(variant: ButtonVariant): ViewStyle | undefined {
  if (feedback.hoverOverlay > 0) {
    return feedback.hoverStyle(buttonInk(variant));
  }
  if (filled(variant)) return { opacity: feedback.hoverFaceOpacity };
  if (variant === "destructive") {
    return { backgroundColor: alpha(colors.destructive, feedback.hoverDestructiveTint) };
  }
  return variant === "ghost" || (variant === "outline" && !control("button").outline.face)
    ? feedback.hoverStyle()
    : secondaryHoverStyle();
}

function restFace(variant: ButtonVariant): ViewStyle {
  if (filled(variant)) return { ...surface("primary").style, opacity: 1 };
  if (variant === "destructive") return control("button").destructive.style;
  if (variant === "outline") return outlineStyle();
  if (variant === "ghost") {
    return {
      backgroundColor: ghostFill(),
      borderColor: "transparent",
    };
  }
  return secondaryStyle();
}

function disabledFace(variant: ButtonVariant): ViewStyle | undefined {
  if (feedback.disabled.replaceFace) {
    if (variant === "ghost") {
      return { backgroundColor: ghostFill(), borderColor: "transparent", boxShadow: "none" };
    }
    if (variant === "outline" && !control("button").outline.face) return outlineStyle();
    return replacedFace(feedback.disabled.style);
  }
  return filled(variant) ? replacedFace(secondaryStyle()) : undefined;
}

const replacedFace = (style: ViewStyle): ViewStyle => ({
  ...style,
  boxShadow: style.boxShadow ?? "none",
  backgroundImage: style.backgroundImage ?? "none",
});

type ButtonInkState = "rest" | "active" | "disabled";

function buttonInkAt(variant: ButtonVariant, state: ButtonInkState): string {
  if (state === "disabled") return feedback.disabled.ink;
  if (filled(variant)) {
    return state === "active" ? feedback.pressedInk("primary") : surface("primary").ink;
  }
  if (variant === "destructive") return control("button").destructive.ink;
  if (state === "active") return feedback.pressedInk("surface");
  return variant === "secondary" ? control("button").secondary.ink : colors.foreground;
}

function ink(live: Live<ButtonVariant>, o?: ButtonLookOptions) {
  const state: ButtonInkState = read(o?.disabled)
    ? "disabled"
    : read(o?.pressed)
      ? "active"
      : "rest";
  return buttonInkAt(read(live) ?? "secondary", state);
}

const iconButtonSizes: Record<IconButtonSize, { get side(): number; glyph: number }> = {
  xs: {
    get side() {
      return controlHeight.sm - 4;
    },
    glyph: pointer ? 12 : 16,
  },
  sm: {
    get side() {
      return controlHeight.sm;
    },
    glyph: pointer ? 13 : 16,
  },
  default: {
    get side() {
      return controlHeight.md;
    },
    glyph: pointer ? 15 : 18,
  },
  lg: {
    get side() {
      return controlHeight.lg;
    },
    glyph: pointer ? 16 : 18,
  },
};

const iconButtonDimensions = (o?: IconButtonLookOptions) =>
  iconButtonSizes[read(o?.size) ?? "default"];

const iconButtonCorner = (o?: IconButtonLookOptions) => {
  const size = read(o?.size);
  return buttonCorner(size === "xs" ? "sm" : (size ?? "default"));
};

function growOn(key: () => unknown) {
  const grow = createAnimatedValue(1);
  let shown = key();
  let active = false;
  let generation = 0;
  effect(() => {
    const next = key();
    if (next === shown) return;
    shown = next;
    if (reduceMotion()) {
      generation++;
      active = false;
      grow.set(1);
      return;
    }
    if (!active) grow.set(0);
    active = true;
    const mine = ++generation;
    void animate(grow, 1, motion.fast).then((result) => {
      if (mine === generation && result.finished) active = false;
    });
  });
  return {
    opacity: grow,
    transform: [
      { scale: grow.interpolate({ inputRange: [0, 1], outputRange: [motionScale.grow, 1] }) },
    ],
  } satisfies ViewStyle;
}
