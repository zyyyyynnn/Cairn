// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, ViewStyle } from "nsh";
import { context, split, View } from "nsh";
import {
  HoverCard as BaseHoverCard,
  type HoverCardProps as BaseHoverCardProps,
  type OpenChangeReason,
} from "nsh/base";

import { control, rounded } from "../../lib/ui/theme";
import { type ButtonProps, type ButtonSize, popupTriggerButton } from "./button";
import { layerMaterial } from "../../lib/ui/layer";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { PopIn, popInStyles, popoverSurface, type PopupPositioning } from "../../lib/ui/popup";
import {
  type ChangeDetails,
  createOpenState,
  createSlot,
  inputSource,
  type OpenState,
} from "../../lib/ui/state";

export type HoverCardOpenChangeReason = OpenChangeReason;

export type HoverCardProps = {
  open?: boolean | null;
  defaultOpen?: boolean;
  openDelay?: number;
  closeDelay?: number;
  children?: JSX.Element;
  onOpenChange?: (open: boolean, details: ChangeDetails<HoverCardOpenChangeReason>) => void;
  onOpen?: () => void;
  onClose?: () => void;
};

export type HoverCardTriggerProps = Omit<ButtonProps, "children" | "size"> & {
  size?: ButtonSize;
  children?: string | JSX.Element;
};

export type HoverCardContentProps = Omit<
  BaseHoverCardProps,
  | "trigger"
  | "open"
  | "defaultOpen"
  | "onOpenChange"
  | "onOpen"
  | "onClose"
  | "children"
  | "placement"
  | "offset"
  | "margin"
> &
  PopupPositioning & {
    compact?: boolean;
    width?: number;
    class?: string;
    classList?: Record<string, boolean | null | undefined>;
    style?: StyleProp<ViewStyle>;
    children?: JSX.Element;
  };

export function HoverCard(props: HoverCardProps) {
  const state = createOpenState<HoverCardOpenChangeReason>({
    get open() {
      return props.open;
    },
    defaultOpen: props.defaultOpen,
    onOpenChange: props.onOpenChange,
  });
  const trigger = createSlot<JSX.Element>();
  const disabledTrigger = { read: () => false };
  return (
    <HoverCardContext.Provider
      value={{
        ...state,
        trigger,
        disabled: () => disabledTrigger.read(),
        setDisabled: (read) => {
          disabledTrigger.read = read;
        },
        get openDelay() {
          return () => props.openDelay;
        },
        get closeDelay() {
          return () => props.closeDelay;
        },
        get onOpen() {
          return () => props.onOpen?.();
        },
        get onClose() {
          return () => props.onClose?.();
        },
      }}
    >
      {props.children}
    </HoverCardContext.Provider>
  );
}

export function HoverCardTrigger(props: HoverCardTriggerProps) {
  const ctx = useHoverCard();
  ctx.setDisabled(() => Boolean(props.disabled));
  ctx.trigger.set(popupTriggerButton(props, () => ctx.open()));
  return null;
}

export function HoverCardContent(props: HoverCardContentProps) {
  const ctx = useHoverCard();
  const [, rest] = split(props, [
    "children",
    "compact",
    "width",
    "class",
    "classList",
    "style",
    "side",
    "align",
    "sideOffset",
    "collisionPadding",
    "testID",
  ]);
  const side = () => props.side ?? "bottom";
  const look = () => lookClasses(popoverSurface({ compact: props.compact, width: props.width }));
  return (
    <BaseHoverCard
      {...rest}
      open={ctx.disabled() ? false : ctx.open()}
      trigger={ctx.trigger.get() ?? <View />}
      placement={side()}
      openDelay={ctx.openDelay()}
      closeDelay={ctx.closeDelay()}
      align={props.align}
      offset={props.sideOffset}
      margin={props.collisionPadding}
      onOpenChange={({ open, reason }) => {
        if (ctx.disabled()) return;
        ctx.setOpen(open, { reason, source: inputSource() });
      }}
      onOpen={ctx.onOpen}
      onClose={ctx.onClose}
      popupMacos={props.popupMacos ?? layerMaterial("popover").popupMacos}
      popupWindows={props.popupWindows ?? layerMaterial("popover").popupWindows}
      popupStyle={{
        ...rounded(control("popup").corner),
        ...popInStyles(side()).style,
      }}
      popupStartingStyle={popInStyles(side()).starting}
      popupEndingStyle={popInStyles(side()).ending}
    >
      <PopIn
        testID={props.testID}
        class={joinClass(look().class, props.class)}
        classList={props.classList}
        style={[look().rest, props.style ?? null]}
      >
        {props.children}
      </PopIn>
    </BaseHoverCard>
  );
}

type HoverCardContextValue = OpenState<HoverCardOpenChangeReason> & {
  trigger: ReturnType<typeof createSlot<JSX.Element>>;
  disabled: () => boolean;
  setDisabled: (read: () => boolean) => void;
  openDelay: () => number | undefined;
  closeDelay: () => number | undefined;
  onOpen: () => void;
  onClose: () => void;
};

const HoverCardContext = context<HoverCardContextValue | null>(null);

function useHoverCard(): HoverCardContextValue {
  const ctx = HoverCardContext();
  if (ctx == null) throw new Error("HoverCard parts must be used within <HoverCard>");
  return ctx;
}
