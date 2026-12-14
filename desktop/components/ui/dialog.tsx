// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, ViewStyle } from "nsh";
import {
  context,
  createMotion,
  effect,
  keyboardFrame,
  platform,
  reduceMotion,
  safeArea,
  Scroll,
  split,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Dialog as BaseDialog, type DialogProps as BaseDialogProps } from "nsh/base";

import { colors, motion, rounded, surface, surfaceBorderWidth, terminal, shape, stroke } from "../../lib/ui/theme";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { createBlurEnter } from "../../lib/ui/motion";
import { backdrop } from "../../lib/ui/popup";
import { createOpenState, type OpenState, type ChangeDetails } from "../../lib/ui/state";
import { pointer } from "../../lib/ui/utils";

export type DialogOpenChangeReason =
  | Parameters<NonNullable<BaseDialogProps["onOpenChange"]>>[0]["reason"]
  | "closePress";

export type DialogProps = {
  open?: boolean | null;
  defaultOpen?: boolean;
  children?: JSX.Element;
  onOpenChange?: (open: boolean, details: ChangeDetails<DialogOpenChangeReason>) => void;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
};

export type DialogContentProps = Omit<
  BaseDialogProps,
  "open" | "onOpenChange" | "onOpen" | "onClose" | "onCancel"
> & {
  width?: number;
  scroll?: boolean;
};

export function Dialog(props: DialogProps) {
  const state = createOpenState<DialogOpenChangeReason>({
    get open() {
      return props.open;
    },
    defaultOpen: props.defaultOpen,
    onOpenChange: props.onOpenChange,
  });
  return (
    <DialogContext.Provider
      value={{
        ...state,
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
    </DialogContext.Provider>
  );
}

export function DialogContent(props: DialogContentProps) {
  const ctx = useDialog();
  const [, rest] = split(props, [
    "width",
    "children",
    "style",
    "backdropStyle",
    "animation",
    "presentation",
    "scroll",
    "class",
  ]);
  const presentation = () => props.presentation;

  const presented = () => presentation() !== undefined && !platform.desktop;

  const entrance = createMotion();
  const blur = createBlurEnter("dialogEnter");
  effect(() => {
    if (!ctx.open()) return;
    untracked(() => {
      if (terminal || reduceMotion()) return;
      const preset = motion.preset("dialogEnter");
      entrance.opacity.set(0);
      entrance.scale.set(preset.fromScale);
      entrance.translateY.set(preset.fromY);
      void entrance.play(motion.enterSpec("dialogEnter"));
      blur.play();
    });
  });

  const body = props.children;
  const content = (
    <>
      {props.scroll === false ? (
        <View style={{ flexGrow: 1, flexShrink: 1 }}>{body}</View>
      ) : (
        <Scroll
          style={{ flexGrow: 1, flexShrink: 1 }}
          contentStyle={{ gap: 12 }}
          keyboardDismissMode="on-drag"
        >
          {body}
        </Scroll>
      )}
    </>
  );

  const card = () => lookClasses(dialogCard());
  const page = () => dialogPage();
  return (
    <BaseDialog
      {...rest}
      presentation={presentation()}
      open={ctx.open()}
      animation={props.animation ?? "fade"}
      onOpenChange={({ open, reason }) => ctx.setOpen(open, { reason })}
      onOpen={ctx.onOpen}
      onClose={ctx.onClose}
      onCancel={ctx.onCancel}
      backdropClass={joinClass(lookClasses(backdrop()).class, props.backdropClass)}
      backdropStyle={props.backdropStyle}
      class={presented() ? joinClass(page().class, props.class) : undefined}
      style={
        presented()
          ? [page().style, props.style ?? null]
          : [dialogBox(props.width ?? cardWidth), splitStyle(props.style).box]
      }
    >
      <If
        when={presented()}
        else={
          <View
            class={joinClass(card().class, props.class)}
            style={[
              card().rest,
              splitStyle(props.style).card,
              terminal ? null : entrance.style,
              blur.style,
            ]}
          >
            {content}
          </View>
        }
      >
        {content}
      </If>
    </BaseDialog>
  );
}

export function dialogPage(fill: ViewStyle["backgroundColor"] = colors.background): {
  class: string;
  style: ViewStyle | undefined;
} {
  const page = lookClasses({
    flex: 1,
    margin: 0,
    width: "100%",
    maxWidth: "100%",
    maxHeight: "100%",
    borderWidth: 0,
    borderColor: "transparent",
    borderRadius: 0,
    padding: 0,
    gap: 0,
    boxShadow: "none",
    ...(terminal ? {} : { backgroundColor: fill }),
  });
  return { class: page.class, style: page.rest };
}

const cardWidth = pointer ? 360 : 320;

function dialogBox(width: number): ViewStyle {
  return {
    margin: "auto",
    width,
    maxWidth: "90%",
    alignSelf: "center",
    maxHeight:
      windowSize().height -
      safeArea().top -
      Math.max(safeArea().bottom, keyboardFrame().height) -
      48,
  };
}

function dialogCard(): ViewStyle {
  const modal = surface("modal").style;
  return {
    flexGrow: 1,
    flexShrink: 1,
    minHeight: 0,
    ...rounded(shape.modal),
    borderWidth: terminal
      ? stroke.hairline
      : surfaceBorderWidth(modal.borderColor as string | undefined),
    padding: 20,
    gap: 12,
    ...(terminal
      ? { borderColor: colors.border }
      : {
          backgroundColor: modal.backgroundColor,
          boxShadow: modal.boxShadow,
          borderColor: modal.borderColor,
        }),
  };
}

const BOX_KEYS =
  /^(margin|flex$|flexGrow|flexShrink|flexBasis|alignSelf|position|zIndex|inset)|^(min|max)?(width|height)$|^(top|bottom|left|right|start|end)$/i;

function splitStyle(style: StyleProp<ViewStyle>): { box: ViewStyle; card: ViewStyle } {
  const box: Record<string, unknown> = {};
  const card: Record<string, unknown> = {};
  const add = (layer: unknown) => {
    if (Array.isArray(layer)) {
      for (const inner of layer) add(inner);
    } else if (layer && typeof layer === "object") {
      for (const [key, value] of Object.entries(layer)) {
        (BOX_KEYS.test(key) ? box : card)[key] = value;
      }
    }
  };
  add(style);
  return { box: box as ViewStyle, card: card as ViewStyle };
}

type DialogContextValue = OpenState<DialogOpenChangeReason> &
  Pick<DialogProps, "onOpen" | "onClose" | "onCancel">;

const DialogContext = context<DialogContextValue | null>(null);

function useDialog() {
  const ctx = DialogContext();
  if (!ctx) throw new Error("Dialog parts must be used within <Dialog>");
  return ctx;
}
