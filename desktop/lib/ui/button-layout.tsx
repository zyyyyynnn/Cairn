import type { JSX, StyleProp, ViewProps, ViewStyle } from "nsh";
import { View } from "nsh";
import { terminal } from "./theme";

export interface ButtonLook {
  readonly style: ViewStyle;
  readonly hoverStyle?: ViewStyle;
  readonly activeStyle?: ViewStyle;
  readonly focusVisibleStyle?: ViewStyle;
  readonly disabledStyle?: ViewStyle;
  readonly hitSlop?: ViewProps["hitSlop"];
}

type ButtonControlProps = Pick<
  ViewProps,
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

interface ButtonControlOptions {
  readonly pressable?: () => boolean;
  readonly pressing?: (on: boolean) => void;
}

export function buttonControl(
  props: ButtonControlProps,
  look: ButtonLook,
  o?: ButtonControlOptions,
) {
  return {
    onPressDown: () => {
      if (!props.disabled && (o?.pressable?.() ?? true)) {
        o?.pressing?.(true);
      }
      props.onPressDown?.();
    },
    onPressUp: () => {
      o?.pressing?.(false);
      props.onPressUp?.();
    },
    get hitSlop() {
      return props.hitSlop ?? look.hitSlop;
    },
    get style() {
      return [look.style, props.style ?? null];
    },
    get hoverStyle() {
      return [look.hoverStyle ?? null, props.hoverStyle ?? null];
    },
    get activeStyle() {
      return [look.activeStyle ?? null, props.activeStyle ?? null];
    },
    get focusVisibleStyle() {
      return [look.focusVisibleStyle ?? null, props.focusVisibleStyle ?? null];
    },
    get disabledStyle() {
      return [look.disabledStyle ?? null, props.disabledStyle ?? null];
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

export function ButtonContent(props: {
  layout?: ViewStyle;
  layoutClass?: string;
  host?: StyleProp<ViewStyle>;
  hostClass?: string;
  children?: JSX.Element;
}) {
  const content = props.children;
  const classes = () =>
    [props.layoutClass, hostLayoutClass(props.hostClass)].filter(Boolean).join(" ") || undefined;
  return (
    <If when={!terminal} else={content}>
      <View
        class={classes()}
        style={[
          props.layout ?? null,
          hostLayout(props.host, props.layout, props.hostClass),
        ]}
      >
        {content}
      </View>
    </If>
  );
}
