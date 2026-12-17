// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { Bounds, JSX, TextStyle, ViewStyle } from "nsh";
import { computed, linkedSignal, signal, split } from "nsh";
import { Tooltip as BaseTooltip, type TooltipProps as BaseTooltipProps } from "nsh/base";

import { font, layerSurface, surfaceBorderWidth } from "../../lib/ui/theme";
import { ShortcutHint } from "../shortcut-hint";
import { layerMaterial } from "../../lib/ui/layer";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { popInStyles, type PopupAlign, type PopupPositioning, type PopupSide } from "../../lib/ui/popup";
import { AsText } from "../../lib/ui/utils";

export type TooltipContentProps = Omit<
  BaseTooltipProps,
  "children" | "placement" | "offset" | "margin"
> &
  PopupPositioning & {
    shortcut?: string;
    children?: string | JSX.Element;
  };

export type TooltipBubbleOptions = {
  shortcut?: string;
  side?: PopupSide;
  placement?: PopupSide;
  align?: PopupAlign;
  sideOffset?: number;
  collisionPadding?: number;
  class?: string;
};

export function TooltipContent(props: TooltipContentProps) {
  return <Bubble {...props} placement={props.side} offset={props.sideOffset} margin={props.collisionPadding} />;
}

export function tooltipBubble(label: string, options?: TooltipBubbleOptions): JSX.Element {
  return <Bubble {...options}>{label}</Bubble>;
}

export function createScrollHints(reset?: () => unknown) {
  type State = { kind: "idle" | "scrolled" } | { kind: "hover" | "focus"; id: symbol };
  const state = linkedSignal<State>(() => {
    reset?.();
    return { kind: "idle" };
  });
  const onScroll = () => {
    if (state().kind !== "scrolled") state.set({ kind: "scrolled" });
  };
  function Hint(props: Omit<TooltipContentProps, "open" | "defaultOpen" | "onOpenChange" | "onLayout">) {
    const id = Symbol();
    let frame: Bounds | undefined;
    const visible = () => {
      const current = state();
      return "id" in current && current.id === id;
    };
    return (
      <Bubble
        {...props}
        open={visible()}
        onLayout={({ bounds }) => {
          if (!visible()) return;
          if (frame && frame.size.height === bounds.size.height && frame.origin.y !== bounds.origin.y) onScroll();
          frame = bounds;
        }}
        onOpenChange={({ open, reason }) => {
          frame = undefined;
          if (!open) {
            if (visible()) state.set({ kind: "idle" });
          } else if (reason === "focus") state.set({ kind: "focus", id });
          else if (state().kind !== "scrolled") state.set({ kind: "hover", id });
        }}
      />
    );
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

function tooltipLook(material: ViewStyle) {
  const { backgroundColor, borderColor: edge, borderWidth: _borderWidth, ...rest } = material;
  const face = lookClasses({
    backgroundColor,
    borderColor: edge,
    borderWidth: surfaceBorderWidth(typeof edge === "string" ? edge : undefined),
    color: layerSurface("tooltip").ink,
  });
  return {
    class: joinClass("flex-row items-center gap-2 rounded-(--radius-md) px-2 py-1", face.class),
    style: {
      ...rest,
      ...(face.rest ?? {}),
      boxShadow: material.boxShadow ?? "none",
    } as ViewStyle,
  };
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
    "align",
    "style",
    "placement",
    "offset",
    "margin",
    "onOpenChange",
  ]);
  const shown = signal(false);
  const material = computed(() => layerMaterial("tooltip"));
  const look = computed(() => tooltipLook(material().style));
  const placement = () => props.placement ?? props.side ?? "top";
  return (
    <BaseTooltip
      {...(material().popupMacos ? { macos: material().popupMacos } : {})}
      {...(material().popupWindows ? { windows: material().popupWindows } : {})}
      {...rest}
      onOpenChange={(event) => {
        shown.set(event.open);
        props.onOpenChange?.(event);
      }}
      placement={placement()}
      align={props.align ?? "center"}
      offset={props.offset ?? props.sideOffset}
      margin={props.margin ?? props.collisionPadding}
      class={joinClass(look().class, props.class)}
      style={[look().style, props.style ?? null, popInStyles(placement()).style]}
      startingStyle={props.startingStyle ?? popInStyles(placement()).starting}
      endingStyle={props.endingStyle}
    >
      <AsText style={tooltipLabel()}>{props.children}</AsText>
      <If when={props.shortcut}>
        {(chord) => (
          <ShortcutHint
            chord={chord()}
            visible={props.open ?? shown()}
            ink={layerSurface("tooltip").ink}
          />
        )}
      </If>
    </BaseTooltip>
  );
}
