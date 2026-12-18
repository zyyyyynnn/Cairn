// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, ScrollingHostProps, StyleProp, ViewStyle } from "nsh";
import {
  cleanup,
  computed,
  context,
  effect,
  keyboardFrame,
  platform,
  reduceMotion,
  safeArea,
  Scroll,
  signal,
  split,
  View,
  windowSize,
} from "nsh";
import { Dialog as BaseDialog, type DialogProps as BaseDialogProps } from "nsh/base";

import {
  colors,
  layerSurface,
  motion,
  rounded,
  surfaceBorderWidth,
  terminal,
  shape,
  stroke,
  type ResolvedSurface,
} from "../../lib/ui/theme";
import { isTopModalRoot, Layers, setModalRootOpen } from "../../lib/ui/layer";
import { joinClass, lookClasses } from "../../lib/ui/look";
import { cssMotion, presetFrameStyles } from "../../lib/ui/motion";
import { backdrop } from "../../lib/ui/popup";
import { createOpenState, inputSource, type OpenState, type ChangeDetails } from "../../lib/ui/state";
import { BODY_BLEED, dialogPage, SurfaceFrame, titleBarInset } from "../../lib/ui/surface";
import { partTestID, pointer } from "../../lib/ui/utils";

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
  | "open"
  | "onOpenChange"
  | "onOpen"
  | "onClose"
  | "onCancel"
  | "presentation"
  | "detents"
  | "detent"
  | "defaultDetent"
  | "grabber"
  | "largestUndimmedDetent"
  | "onDetentChange"
  | "closeOnSwipe"
> & {
  systemPresentation?: "fullScreen";
  autoFocus?: boolean;
  width?: number;
  scroll?: boolean;
  fadingEdgeLength?: ScrollingHostProps["fadingEdgeLength"];
  class?: string;
  style?: StyleProp<ViewStyle>;
  boxStyle?: StyleProp<ViewStyle>;
  children?: JSX.Element;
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
    "systemPresentation",
    "width",
    "boxStyle",
    "children",
    "style",
    "backdropStyle",
    "animation",
    "scroll",
    "fadingEdgeLength",
    "class",
  ]);
  const presented = () => props.systemPresentation !== undefined && !platform.desktop;
  const instant = () => props.animation === "none" || presented() || terminal || reduceMotion();
  // NSH Dialog rebuilds its modal host whenever the open prop is written, even with the same value,
  // dropping keyboard focus inside the card; keep open change-driven through a computed.
  const opened = computed(() => ctx.open());
  const root = {};
  const frames = presetFrameStyles("dialogEnter");
  const entered = signal(instant() || !ctx.open());
  let enterFrame: number | undefined;
  function startEnter() {
    if (entered() || instant()) {
      entered.set(true);
      return;
    }
    cancelAnimationFrame(enterFrame);
    enterFrame = requestAnimationFrame(() => {
      enterFrame = requestAnimationFrame(() => { entered.set(true); });
    });
  }
  cleanup(() => {
    cancelAnimationFrame(enterFrame);
    setModalRootOpen(root, false);
  });
  effect(() => {
    setModalRootOpen(root, opened());
  });
  if (opened()) startEnter();
  const backdropPhase = (): ViewStyle | null => {
    if (instant()) return null;
    return {
      ...cssMotion(motion.fast),
      transitionProperty: "opacity",
      opacity: entered() ? 1 : 0,
    };
  };
  const phaseStyle = (): ViewStyle | null => entered() ? null : frames.starting ?? null;
  const readBody = () => props.children;
  const content =
    props.scroll === false ? (
      <View style={CARD_BODY_FILL}>{readBody()}</View>
    ) : (
      <Scroll
        scrollsToTop={false}
        style={{ ...CARD_BODY_FILL, margin: -BODY_BLEED }}
        contentStyle={{ gap: 12, padding: BODY_BLEED }}
        keyboardDismissMode="on-drag"
        fadingEdgeLength={props.fadingEdgeLength ?? 0}
      >
        {readBody()}
      </Scroll>
    );
  const card = () => lookClasses(dialogCard());
  const page = () => dialogPage();
  return (
    <BaseDialog
      {...rest}
      presentation={props.systemPresentation}
      open={opened()}
      animation={presented() ? (props.animation ?? "fade") : "none"}
      onOpenChange={({ open, reason }) => ctx.setOpen(open, { reason, source: inputSource() })}
      onOpen={() => { startEnter(); ctx.onOpen?.(); }}
      onClose={ctx.onClose}
      onCancel={ctx.onCancel}
      backdropClass={joinClass(lookClasses(backdrop()).class, props.backdropClass)}
      backdropStyle={[backdropPhase(), props.backdropStyle ?? null]}
      style={
        presented()
          ? undefined
          : [dialogBox(props.width ?? cardWidth), clampedBoxStyle(props.boxStyle ?? null)]
      }
    >
      <>
        <If
          when={presented()}
          else={
            <SurfaceFrame
              look={cardSurface(layerSurface("modal"), flattened(props.style ?? null))}
              class={joinClass(card().class, props.class)}
              style={[card().rest, props.style ?? null, frames.style, phaseStyle()]}
            >
              {content}
            </SurfaceFrame>
          }
        >
          <View
            testID={partTestID(props.testID, "page")}
            class={joinClass(page().class, props.class)}
            style={[page().style, props.style ?? null, clampedBoxStyle(props.boxStyle ?? null)]}
          >
            {content}
          </View>
        </If>
        {() => (isTopModalRoot(root) ? <Layers /> : null)}
      </>
    </BaseDialog>
  );
}

const CARD_BODY_FILL = { flexGrow: 1, flexShrink: 1, minHeight: 0 } as const;
const cardWidth = pointer ? 360 : 320;

function dialogCap(): number {
  return Math.max(
    0,
    windowSize().height -
      safeArea().top -
      titleBarInset("top") -
      Math.max(safeArea().bottom, keyboardFrame().height) -
      48,
  );
}

function dialogBox(width: number): ViewStyle {
  return {
    margin: "auto",
    width,
    maxWidth: "90%",
    alignSelf: "center",
    maxHeight: dialogCap(),
  };
}

function clampedBoxStyle(style: StyleProp<ViewStyle>): ViewStyle {
  const flat = flattened(style);
  const cap = dialogCap();
  const clamp = <T extends ViewStyle["height"]>(value: T): T =>
    (typeof value === "number" ? Math.min(value, cap) : value) as T;
  return {
    ...flat,
    ...(flat.maxHeight !== undefined ? { maxHeight: clamp(flat.maxHeight) } : null),
    ...(flat.height !== undefined ? { height: clamp(flat.height) } : null),
  };
}

function dialogCard(): ViewStyle {
  const modal = terminal ? null : layerSurface("modal").materialStyle;
  const edge = modal?.borderColor;
  return {
    flexGrow: 1,
    flexShrink: 1,
    minHeight: 0,
    ...rounded(shape.modal),
    borderWidth: terminal
      ? stroke.hairline
      : surfaceBorderWidth(typeof edge === "string" ? edge : undefined),
    padding: 20,
    gap: 12,
    ...(modal ?? {}),
    ...(terminal ? { borderColor: colors.border } : null),
  };
}

function cardSurface(modal: ResolvedSurface, own: ViewStyle): ResolvedSurface {
  return own.backgroundColor === undefined ? modal : { ...modal, platformProps: {} };
}

function flattened(style: StyleProp<ViewStyle>): ViewStyle {
  const one: Record<string, unknown> = {};
  const add = (layer: unknown) => {
    if (Array.isArray(layer)) {
      for (const inner of layer) add(inner);
    } else if (layer && typeof layer === "object") {
      Object.assign(one, layer);
    }
  };
  add(style);
  return one as ViewStyle;
}

type DialogContextValue = OpenState<DialogOpenChangeReason> &
  Pick<DialogProps, "onOpen" | "onClose" | "onCancel">;

const DialogContext = context<DialogContextValue | null>(null);

function useDialog() {
  const ctx = DialogContext();
  if (!ctx) throw new Error("Dialog parts must be used within <Dialog>");
  return ctx;
}
