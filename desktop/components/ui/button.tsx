// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, TextStyle, ViewStyle } from "nsh";
import {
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
  tints,
} from "../../lib/ui/theme";
import type { AnyColorKey } from "../../lib/ui/theme";
import { disabledFade } from "../../lib/ui/feedback";
import { Icon, IconLabel, type IconSource } from "../../lib/ui/icons";
import { inkClass, joinClass, lookClasses, tintClass, weightClass } from "../../lib/ui/look";
import { buttonStateTransition } from "../../lib/ui/motion";
import {
  type ButtonLook,
  ButtonContent,
  buttonControl,
} from "../../lib/ui/button-layout";
import { AsText, type Live, pointer, read } from "../../lib/ui/utils";
import { Spinner } from "./spinner";

export type ButtonProps = Omit<BaseButtonProps, "children" | "busy"> & {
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
  const options: ButtonLookOptions = {
    size: () => props.size,
    selected: () => props.selected,
    disabled: () => props.disabled,
    pending: () => props.pending,
    pressed: pressing,
    expanded: () => isOpen(),
  };
  const look = buttonLook(variant, options);
  const glyph = buttonGlyph(variant, options);
  const grow = growOn(() => (props.pending ? "pending" : props.icon));

  const content = (
    <>
      <If when={props.pending || (props.icon && !terminal)}>
        <View style={grow}>
          <If
            when={props.pending}
            else={<Icon icon={props.icon!} {...glyph} class={tintClass(props.class)} />}
          >
            <Spinner diameter={glyph.size} tint={glyph.tint} />
          </If>
        </View>
      </If>
      <AsText style={buttonLabel(options)}>{props.children}</AsText>
    </>
  );
  return (
    <BaseButton
      {...rest}
      {...buttonControl(props, look, {
        pressable: () => !props.pending,
        pressing: (on) => pressing.set(on),
      })}
      class={joinClass(look.class, props.class)}
      selectedStyle={[look.selectedStyle, props.selectedStyle ?? null]}
      busy={props.pending}

      onPress={() => !props.pending && props.onPress?.()}
    >
      <ButtonContent
        layout={BUTTON_CONTENT}
        host={[look.style, props.style ?? null]}
        hostClass={props.class}
      >
        {content}
      </ButtonContent>
    </BaseButton>
  );
}

export type IconButtonProps = Omit<BaseButtonProps, "children" | "accessibilityLabel" | "busy"> & {
  variant?: IconButtonVariant;
  size?: IconButtonSize;
  accessibilityLabel: string;
  icon?: IconSource;
  children?: JSX.Element;
};

export function IconButton(props: IconButtonProps) {
  const [, rest] = split(props, [
    ...STYLE_KEYS,
    "variant",
    "size",
    "icon",
    "children",
    "onPressDown",
    "onPressUp",
  ]);
  const options: IconButtonLookOptions = {
    selected: () => props.selected,
    variant: () => props.variant,
    size: () => props.size,
    disabled: () => props.disabled,
  };
  const look = iconButtonLook(options);
  const glyph = iconButtonGlyph(options);
  const content = (
    <>
      <If when={props.icon}>
        <IconLabel
          icon={props.icon!}
          label={props.accessibilityLabel}
          size={glyph.size}
          tint={glyph.tint}
          class={tintClass(props.class)}
        />
      </If>
      {props.children}
    </>
  );
  return (
    <BaseButton
      {...rest}
      {...buttonControl(props, look)}
      class={joinClass(look.class, props.class)}
      selectedStyle={[look.selectedStyle, props.selectedStyle ?? null]}
    >
      <ButtonContent
        layout={ICON_CONTENT}
        host={[look.style, props.style ?? null]}
        hostClass={props.class}
      >
        {content}
      </ButtonContent>
    </BaseButton>
  );
}

type PopupTrigger = Omit<ButtonProps, "children" | "size"> & {
  size?: ButtonSize | "icon";
  children?: string | JSX.Element;
};

export function popupTriggerButton(props: PopupTrigger, open: () => boolean) {
  const kids = props.children;

  const button = props as Omit<PopupTrigger, "size"> & { size?: ButtonSize };
  return (
    <If
      when={props.size === "icon"}
      else={
        <If when={typeof kids === "string" || props.icon != null} else={kids ?? <View />}>
          <Button {...button} variant={props.variant ?? "secondary"} expanded={open()} />
        </If>
      }
    >
      <Button
        {...button}
        variant={props.variant ?? "secondary"}
        size="default"
        accessibilityLabel={
          props.accessibilityLabel ?? (typeof kids === "string" ? kids : undefined)
        }
        expanded={Boolean(props.selected) || open()}
        style={[{ width: controlHeight.md, paddingHorizontal: 0 }, props.style ?? null]}
      />
    </If>
  );
}

export type ButtonVariant = "default" | "secondary" | "outline" | "ghost" | "destructive";

export type ButtonSize = "sm" | "default" | "lg";

export interface ButtonLookOptions {
  size?: Live<ButtonSize | undefined>;
  selected?: Live<boolean | undefined>;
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
    inkClass(buttonInkAt(v, "selected"), "selected"),
    inkClass(buttonInkAt(v, "active"), "active"),
    weight,
    open,
  ];
}

function openFill(o: ButtonLookOptions | undefined, variant: ButtonVariant | undefined) {
  if (read(o?.disabled) || read(o?.pending) || read(o?.selected) || !read(o?.expanded)) {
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

    get selectedStyle(): ViewStyle | undefined {
      const variant = v();

      if (read(o?.disabled) && (feedback.disabled.replaceFace || filled(variant))) {
        return undefined;
      }
      if (filled(variant)) {
        return { ...surface("primary").style, opacity: feedback.selectedFaceOpacity };
      }
      if (variant === "destructive") {
        const look = control("button").destructive;
        return {
          boxShadow: look.style.boxShadow,
          backgroundColor: alpha(colors.destructive, feedback.selectedDestructiveTint),
          backgroundImage: "none",
          borderColor: look.edge ?? "transparent",
        };
      }
      return control("button").pressed.style;
    },
    get hoverStyle(): ViewStyle | undefined {
      if (idle() || read(o?.selected)) return undefined;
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
      return pressed;
    },
    get focusVisibleStyle(): ViewStyle {
      const variant = v();
      if (variant === "ghost" && !read(o?.selected)) return feedback.hoverStyle();
      const ink = variant === "destructive" ? colors.destructive
        : filled(variant) || read(o?.selected) ? colors.primaryForeground : undefined;
      return feedback.focusRing({ ink });
    },

    get disabledStyle(): ViewStyle {
      return { ...disabledFace(v()), ...disabledFade() };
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
  selected?: Live<boolean | undefined>;
  variant?: Live<IconButtonVariant | undefined>;
  size?: Live<IconButtonSize | undefined>;
  disabled?: Live<boolean | undefined>;
}

export function iconButtonLook(o: IconButtonLookOptions = {}) {
  return lookAsClasses(
    iconButtonStyles(o),
    undefined,
    () => iconButtonClasses(o),
  );
}

function iconButtonClasses(o: IconButtonLookOptions): (string | undefined)[] {
  if (read(o.disabled)) return [inkClass(feedback.disabled.ink)];
  return [inkClass(iconButtonInk(o)), inkClass(iconButtonInk(o, true), "selected")];
}

function iconButtonInk(o: IconButtonLookOptions, selected = false): string {
  if (selected) return control("button").pressed.ink;
  if (read(o.variant) === "destructive") return colors.destructive;
  if (read(o.variant) === "secondary") return control("button").secondary.ink;
  return read(o.variant) === "outline" ? colors.foreground : colors.mutedForeground;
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
        ...(outline()
          ? outlineStyle()
          : { borderColor: "transparent", backgroundColor: ghostFill() }),
        ...(raised() ? secondaryStyle() : {}),
        ...buttonStateTransition(),
      };
    },

    get selectedStyle(): ViewStyle | undefined {
      if (read(o.disabled) && feedback.disabled.replaceFace) return undefined;
      return { borderColor: "transparent", boxShadow: "none", ...control("button").pressed.style };
    },
    get hoverStyle(): ViewStyle | undefined {
      if (read(o.selected) || read(o.disabled)) return undefined;
      if (feedback.hoverOverlay > 0) {
        return feedback.hoverStyle(
          destructive() ? "destructive" : raised() ? "primary-foreground" : "foreground",
        );
      }
      return destructive()
        ? { backgroundColor: tints.destructive }
        : raised() || (outline() && control("button").outline.face)
          ? secondaryHoverStyle()
          : feedback.hoverStyle();
    },
    get activeStyle(): ViewStyle | undefined {
      if (read(o.disabled)) return undefined;
      const selected = !!read(o.selected);
      const intent = selected
        ? "primary"
        : destructive()
          ? "destructive"
          : raised() || (outline() && control("button").outline.face)
            ? "surface"
            : outline()
              ? "outline"
              : "ghost";
      const pressed = feedback.press(intent, {
        compact: true,
        ink: selected
          ? "primary-foreground"
          : destructive()
            ? "destructive"
            : raised()
              ? "primary-foreground"
              : "foreground",
        outlineBorder: control("button").outlineEdge,
      }).activeStyle;
      const style = intent === "surface" || intent === "outline" ? stateShade(pressed) : pressed;
      return style;
    },
    get focusVisibleStyle(): ViewStyle {
      return read(o.selected) ? feedback.focusRing({ ink: colors.primaryForeground }) : this.hoverStyle ?? {};
    },

    get disabledStyle(): ViewStyle {
      const disabled = feedback.disabled;
      if (!disabled.replaceFace) return disabledFade();
      if (raised() || (outline() && control("button").outline.face)) {
        return replacedFace(disabled.style);
      }
      if (outline()) return outlineStyle();
      return { borderColor: "transparent", backgroundColor: ghostFill(), boxShadow: "none" };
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
      return iconButtonInk(o, !!read(o.selected));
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
  const selected = computed(() => lookClasses(looks.selectedStyle));
  const selectedClass = computed(() => lookClasses(looks.selectedStyle, "selected"));
  const hoverClass = computed(() => lookClasses(looks.hoverStyle, "hover"));
  const activeClass = computed(() => lookClasses(looks.activeStyle, "active"));
  const focusVisible = computed(() => lookClasses(looks.focusVisibleStyle));
  const focusVisibleClass = computed(() => lookClasses(looks.focusVisibleStyle, "focus-visible"));
  const disabled = computed(() => lookClasses(looks.disabledStyle));
  const disabledClass = computed(() => lookClasses(looks.disabledStyle, "disabled"));
  return {
    get class(): string {
      return [
        face().class,
        selectedClass().class,
        ...(classes?.() ?? []),
        hoverClass().class,
        activeClass().class,
        focusVisibleClass().class,
        disabledClass().class,
      ]
        .filter(Boolean)
        .join(" ");
    },
    get style(): ViewStyle {
      return { ...face().rest, ...extra?.() };
    },

    get selectedStyle(): ViewStyle | undefined {
      return selected().rest;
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
    get disabledStyle(): ViewStyle | undefined {
      return disabled().rest;
    },
    get hitSlop(): number | undefined {
      return looks.hitSlop as number | undefined;
    },
  };
}

interface LookStates extends ButtonLook {
  readonly selectedStyle?: ViewStyle;
}

const STYLE_KEYS = [
  "style",
  "selectedStyle",
  "hoverStyle",
  "activeStyle",
  "focusVisibleStyle",
  "disabledStyle",
  "hitSlop",
] as const;

const dimensions = (o?: ButtonLookOptions) => buttonSizes[read(o?.size) ?? "default"];

const filled = (variant: ButtonVariant) => variant === "default";

const buttonInk = (variant: ButtonVariant, selected = false): AnyColorKey =>
  filled(variant)
    ? "primary-foreground"
    : variant === "destructive"
      ? "destructive"
      : (variant === "secondary" || variant === "outline") && selected
        ? "primary-foreground"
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
    return feedback.hoverStyle(buttonInk(variant, false));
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

type ButtonInkState = "rest" | "selected" | "active" | "disabled";

function buttonInkAt(variant: ButtonVariant, state: ButtonInkState): string {
  if (state === "disabled") return feedback.disabled.ink;
  if (filled(variant)) {
    return state === "active" ? feedback.pressedInk("primary") : surface("primary").ink;
  }
  if (variant === "destructive") return control("button").destructive.ink;

  if (state === "selected") return control("button").pressed.ink;
  if (state === "active") return feedback.pressedInk("surface");

  return variant === "secondary" ? control("button").secondary.ink : colors.foreground;
}

function ink(live: Live<ButtonVariant>, o?: ButtonLookOptions) {
  const state: ButtonInkState = read(o?.disabled)
    ? "disabled"
    : read(o?.pressed)
      ? "active"
      : read(o?.selected)
        ? "selected"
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
  effect(() => {
    const next = key();
    if (next === shown) return;
    shown = next;
    if (reduceMotion()) return;
    grow.set(0);
    void animate(grow, 1, motion.fast);
  });
  return {
    opacity: grow,
    transform: [{ scale: grow.interpolate({ inputRange: [0, 1], outputRange: [0.5, 1] }) }],
  } satisfies ViewStyle;
}
