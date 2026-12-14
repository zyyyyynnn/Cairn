// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, ViewStyle } from "nsh";
import { context, split, View } from "nsh";
import {
  HoverCard as BaseHoverCard,
  Popover as BasePopover,
  type OpenChangeReason,
  type PopoverProps as BasePopoverProps,
} from "nsh/base";

import { type ButtonProps, type ButtonSize, popupTriggerButton } from "./button";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { PopIn, popoverSurface, type PopupPositioning } from "../../lib/ui/popup";
import {
  createOpenState,
  createSlot,
  type OpenState,
  type Slot,
  type ChangeDetails,
} from "../../lib/ui/state";

export type PopoverOpenChangeReason = OpenChangeReason;

export type PopoverProps = {
  open?: boolean | null;
  defaultOpen?: boolean;
  children?: JSX.Element;
  onOpenChange?: (open: boolean, details: ChangeDetails<PopoverOpenChangeReason>) => void;
  openOnHover?: boolean;
  openDelay?: number;
  closeDelay?: number;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
};

export type PopoverContentProps = Omit<
  BasePopoverProps,
  | "trigger"
  | "open"
  | "defaultOpen"
  | "onOpenChange"
  | "onOpen"
  | "onClose"
  | "onCancel"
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

export type PopoverTriggerProps = Omit<ButtonProps, "children" | "size"> & {
  size?: ButtonSize | "icon";
  children?: string | JSX.Element;
};

export function Popover(props: PopoverProps) {
  const state = createOpenState<OpenChangeReason>({
    get open() {
      return props.open;
    },
    defaultOpen: props.defaultOpen,
    onOpenChange: props.onOpenChange,
  });
  const trigger = createSlot<JSX.Element>();

  const disabledTrigger = { read: () => false };
  return (
    <PopoverContext.Provider
      value={{
        ...state,
        trigger,
        disabled: () => disabledTrigger.read(),
        setDisabled: (read) => {
          disabledTrigger.read = read;
        },
        openOnHover: () => Boolean(props.openOnHover),
        openDelay: () => props.openDelay,
        closeDelay: () => props.closeDelay,
        get onOpen() {
          return props.onOpen;
        },
        get onClose() {
          return props.onClose;
        },
        get onCancel() {
          return props.onCancel;
        },
      }}
    >
      {props.children}
    </PopoverContext.Provider>
  );
}

export function PopoverTrigger(props: PopoverTriggerProps) {
  const ctx = usePopover();
  ctx.setDisabled(() => Boolean(props.disabled));

  ctx.trigger.set(popupTriggerButton(props, () => ctx.open()));
  return null;
}

export function PopoverContent(props: PopoverContentProps) {
  const ctx = usePopover();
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
    "closeOnEscape",
    "closeOnPressOutside",
    "testID",
  ]);
  const side = () => props.side ?? "bottom";

  const look = () => lookClasses(popoverSurface({ compact: props.compact, width: props.width }));
  const panel = () => (
    <PopIn
      side={side()}
      testID={props.testID}
      class={joinClass(look().class, props.class)}
      classList={props.classList}
      style={[look().rest, props.style ?? null]}
    >
      {props.children}
    </PopIn>
  );

  return (
    <If
      when={ctx.openOnHover()}
      else={
        <BasePopover
          {...rest}
          open={ctx.disabled() ? false : ctx.open()}
          trigger={ctx.trigger.get() ?? <View />}
          placement={side()}
          align={props.align}
          offset={props.sideOffset}
          margin={props.collisionPadding}
          closeOnEscape={props.closeOnEscape}
          closeOnPressOutside={props.closeOnPressOutside}
          onOpenChange={({ open, reason }) => {
            if (ctx.disabled()) return;
            ctx.setOpen(open, { reason });
          }}
          onOpen={ctx.onOpen}
          onClose={ctx.onClose}
          onCancel={ctx.onCancel}
        >
          {panel}
        </BasePopover>
      }
    >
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
          ctx.setOpen(open, { reason });
        }}
        onOpen={ctx.onOpen}
        onClose={ctx.onClose}
      >
        {panel}
      </BaseHoverCard>
    </If>
  );
}

type PopoverContextValue = OpenState<OpenChangeReason> & {
  trigger: Slot<JSX.Element>;
  disabled: () => boolean;
  setDisabled: (read: () => boolean) => void;
  openOnHover: () => boolean;
  openDelay: () => number | undefined;
  closeDelay: () => number | undefined;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
};

const PopoverContext = context<PopoverContextValue | null>(null);

function usePopover() {
  const ctx = PopoverContext();
  if (!ctx) throw new Error("Popover parts must be used within <Popover>");
  return ctx;
}
