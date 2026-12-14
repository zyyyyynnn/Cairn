// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { platform, reduceMotion, split } from "nsh";
import {
  Scrollbar as BaseScrollbar,
  type ScrollbarProps as BaseScrollbarProps,
  type ScrollbarTheme,
} from "nsh/base";

import { motion } from "../../lib/ui/theme";
import { joinClass } from "../../lib/ui/look";
import { cssMotion } from "../../lib/ui/motion";

export type ScrollbarProps = BaseScrollbarProps;

function Bar(props: ScrollbarProps) {
  const part = () =>
    ((props.axis ?? "vertical") === "horizontal"
      ? scrollbarTheme.horizontal
      : scrollbarTheme.vertical) ?? {};
  const [, rest] = split(props, ["class", "style", "thumbClass", "thumbStyle", "mode", "motion", "axis", "minThumbLength", "accessibilityLabel"]);
  return (
    <BaseScrollbar
      {...rest}
      axis={props.axis}
      mode={props.mode ?? scrollbarTheme.mode}
      motion={props.motion ?? scrollbarTheme.motion}
      minThumbLength={props.minThumbLength ?? scrollbarTheme.minThumbLength}
      accessibilityLabel={props.accessibilityLabel ?? part().accessibilityLabel}
      class={joinClass(part().class ?? "", props.class)}
      style={[part().style ?? null, props.style ?? null]}
      thumbClass={joinClass(part().thumbClass ?? "", props.thumbClass)}
      thumbStyle={[part().thumbStyle ?? null, props.thumbStyle ?? null]}
    />
  );
}

export const Scrollbar = Bar as typeof Bar & {
  setTheme(theme?: ScrollbarTheme | null): void;
};

Scrollbar.setTheme = (theme?: ScrollbarTheme | null) => {
  BaseScrollbar.setTheme(theme === undefined ? scrollbarTheme : theme);
};

const touch = !platform.desktop;
const engagement = touch ? 8 / 3 : 8 / 6;
const fill = "bg-ring hover:bg-muted-foreground active:bg-muted-foreground";
const thumbStyle = () => ({
  transitionProperty: reduceMotion() ? "none" : "transform",
  ...cssMotion(motion.fast),
});

export const scrollbarTheme: ScrollbarTheme = {
  mode: "always",
  minThumbLength: 40,
  get vertical() {
    return {
      accessibilityLabel: "Scrollbar",
      class: `absolute inset-y-0 right-0 w-4 items-end ${touch ? "p-0.5" : "p-1"}`,
      thumbClass: `${touch ? "w-[3px]" : "w-1.5"} rounded-full origin-right hover:scale-x-[${engagement}] active:scale-x-[${engagement}] ${fill}`,
      thumbStyle: thumbStyle(),
    };
  },
  get horizontal() {
    return {
      accessibilityLabel: "Scrollbar",
      class: "absolute inset-x-0 bottom-0 items-end",
      style: { height: 12, paddingVertical: touch ? 4 : 3 },
      thumbClass: `${touch ? "h-[3px]" : "h-1.5"} rounded-full origin-bottom hover:scale-y-[${engagement}] active:scale-y-[${engagement}] ${fill}`,
      thumbStyle: thumbStyle(),
    };
  },
};
