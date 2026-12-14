// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { Bounds, JSX, TextStyle, ViewStyle } from "nsh";
import { signal, split } from "nsh";
import { Tooltip as BaseTooltip, type TooltipProps as BaseTooltipProps } from "nsh/base";

import { font, surface, surfaceBorderWidth } from "../../lib/ui/theme";
import { ShortcutHint } from "../shortcut-hint";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { popInStyles, type PopupPositioning, type PopupSide } from "../../lib/ui/popup";
import { AsText } from "../../lib/ui/utils";

export type TooltipContentProps = Omit<
  BaseTooltipProps,
  "children" | "placement" | "offset" | "margin"
> &
  PopupPositioning & {
    shortcut?: string;
    children?: string | JSX.Element;
  };

export function TooltipContent(props: TooltipContentProps) {
  return <Bubble {...props} placement={props.side} offset={props.sideOffset} margin={props.collisionPadding} />;
}

export function tooltipBubble(label: string, options?: { shortcut?: string; placement?: PopupSide }): JSX.Element {
  return <Bubble shortcut={options?.shortcut} placement={options?.placement}>{label}</Bubble>;
}

export function createScrollHints() {
  type State = { kind: "idle" | "scrolled" } | { kind: "hover" | "focus"; id: symbol };
  const state = signal<State>({ kind: "idle" });
  const onScroll = () => { if (state().kind !== "scrolled") state.set({ kind: "scrolled" }); };
  function Hint(props: Omit<TooltipContentProps, "open" | "defaultOpen" | "onOpenChange" | "onLayout">) {
    const id = Symbol();
    let frame: Bounds | undefined;
    const visible = () => {
      const current = state();
      return "id" in current && current.id === id;
    };
    return <Bubble {...props} open={visible()} onLayout={({ bounds }) => {
      if (!visible()) return;
      if (frame && frame.size.height === bounds.size.height && frame.origin.y !== bounds.origin.y) onScroll();
      frame = bounds;
    }} onOpenChange={({ open, reason }) => {
      frame = undefined;
      if (!open) {
        if (visible()) state.set({ kind: "idle" });
      } else if (reason === "focus") state.set({ kind: "focus", id });
      else if (state().kind !== "scrolled") state.set({ kind: "hover", id });
    }} />;
  }
  return {
    Hint,
    keyboard: () => state().kind === "focus",
    pointer: () => state().kind === "idle" || state().kind === "hover",
    onScroll,
    onMouseMove: () => {
      if (state().kind === "scrolled" || state().kind === "focus") state.set({ kind: "idle" });
    },
  };
}

function tooltipLook() {
  return {
    class: "flex-row items-center gap-2 rounded-(--radius-md) px-2 py-1",
    style: {
      get boxShadow() {
        return surface("hint").style.boxShadow ?? "none";
      },
    } satisfies ViewStyle,
  };
}

function bubbleColors(): string {
  const look = surface("hint");
  const edge = look.style.borderColor;
  return lookClasses({
    backgroundColor: look.style.backgroundColor,
    borderColor: edge,
    borderWidth: surfaceBorderWidth(typeof edge === "string" ? edge : undefined),
    color: look.ink,
  }).class;
}

function tooltipLabel(): TextStyle {
  return { fontSize: font.size("detail"), lineHeight: font.lineHeight("detail") };
}

type BubbleProps = TooltipContentProps & {
  placement?: BaseTooltipProps["placement"];
  offset?: number;
  margin?: number;
};

function Bubble(props: BubbleProps) {
  const [, rest] = split(props, [
    "children",
    "shortcut",
    "class",
    "side",
    "sideOffset",
    "collisionPadding",
    "onOpenChange",
  ]);
  const shown = signal(false);
  const look = tooltipLook();
  const popIn = () => popInStyles(props.placement ?? props.side ?? "top");
  return (
    <BaseTooltip
      {...rest}
      onOpenChange={event => {
        shown.set(event.open);
        props.onOpenChange?.(event);
      }}
      class={joinClass(`${look.class} ${bubbleColors()}`, props.class)}
      style={[look.style, popIn().style, props.style ?? null]}
      startingStyle={props.startingStyle ?? popIn().starting}
    >
      <AsText style={tooltipLabel()}>{props.children}</AsText>
      <If when={props.shortcut}>{chord =>
        <ShortcutHint chord={chord()} visible={props.open ?? shown()} ink={surface("hint").ink} />
      }</If>
    </BaseTooltip>
  );
}
