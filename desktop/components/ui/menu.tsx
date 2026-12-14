// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, TextStyle, ViewProps, ViewStyle } from "nsh";
import { context, horizontalSizeClass, platform, split, Text, View } from "nsh";
import {
  Menu as BaseMenu,
  MenuItem as BaseMenuItem,
  MenuSeparator as BaseMenuSeparator,
  type MenuItemProps as BaseMenuItemProps,
  type MenuProps as BaseMenuProps,
  type MenuSeparatorProps as BaseMenuSeparatorProps,
  type OpenChangeReason,
  Submenu as BaseSubmenu,
  type SubmenuProps as BaseSubmenuProps,
} from "nsh/base";

import {
  colors,
  control,
  controlHeight,
  cornerCurve,
  feedback,
  iconSize,
  pairedInk,
  rounded,
  font,
  shape,
  stroke,
  surface,
  surfaceBorderWidth,
} from "../../lib/ui/theme";
import { type ButtonProps, type ButtonSize, popupTriggerButton } from "./button";
import { fillInkClass } from "../../lib/ui/feedback";
import { ChevronLeft, ChevronRight, Icon, type IconSource } from "../../lib/ui/icons";
import { joinClass, lookClasses, tintClass, weightClass } from "../../lib/ui/look";
import {
  backdrop,
  MenuMark,
  menuIndicator,
  popInStyles,
  itemRadius,
  itemSpacing,
  listPadding,
  type PopupPositioning,
  type PopupSide,
  popupSurface,
  rowVerticalPad,
} from "../../lib/ui/popup";
import {
  baseChange,
  createOpenState,
  createSlot,
  type OpenState,
  type Slot,
  type ChangeDetails,
} from "../../lib/ui/state";
import { AsText, pointer } from "../../lib/ui/utils";

export interface MenuItemDimensions {
  height: number;
  font: number;
  note: number;
  icon: number;
}

export interface MenuItemLookOptions {
  inset?: boolean;
  style?: ViewStyle;
}

export interface MenuItemTextOptions {
  destructive?: boolean;
}

export interface MenuPopupOptions {
  side?: PopupSide;
  minWidth?: number;
}

export type SubmenuRowProps = Omit<ViewProps, "children"> & {
  children?: string | JSX.Element;
  lead?: JSX.Element;
  disabled?: boolean;
  inset?: boolean;
};

export type MenuOpenChangeReason = OpenChangeReason;

export type MenuProps = {
  open?: boolean | null;
  defaultOpen?: boolean;
  children?: JSX.Element;
  onOpenChange?: (open: boolean, details: ChangeDetails<MenuOpenChangeReason>) => void;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
};

export type MenuContentProps = Omit<
  BaseMenuProps,
  | "trigger"
  | "open"
  | "defaultOpen"
  | "onOpenChange"
  | "onOpen"
  | "onClose"
  | "onCancel"
  | "placement"
  | "offset"
  | "margin"
> &
  PopupPositioning & {
    minWidth?: number;
    children?: JSX.Element;
  };

export type MenuTriggerProps = Omit<ButtonProps, "children" | "size"> & {
  size?: ButtonSize | "icon";
  children?: string | JSX.Element;
};

export type MenuItemProps = Omit<BaseMenuItemProps, "children" | "onSelect"> & {
  onSelect?: (details: ChangeDetails) => void;
  children?: string | JSX.Element;
  inset?: boolean;
  icon?: IconSource;
  description?: string;
};

export type MenuCheckboxItemProps = Omit<MenuItemProps, "checked"> & {
  checked?: boolean | null;
};

export type MenuRadioItemProps = Omit<MenuItemProps, "checked"> & {
  checked?: boolean | null;
};

export type MenuSeparatorProps = BaseMenuSeparatorProps;

export type MenuSubProps = {
  children?: JSX.Element;
  disabled?: boolean;
};

export type MenuSubTriggerProps = Omit<SubmenuRowProps, "disabled"> & {
  disabled?: boolean;
};

export type MenuSubContentProps = Omit<BaseSubmenuProps, "trigger" | "children" | "offset"> & {
  sideOffset?: number;
  children?: JSX.Element;
};

export function SubmenuRow(props: SubmenuRowProps) {
  const [, rest] = split(props, ["children", "lead", "disabled", "inset", "style"]);
  return (
    <SubmenuRowFrame {...rest} disabled={props.disabled} inset={props.inset} style={props.style}>
      {props.lead}
      {(() => {
        const kids = props.children;
        if (kids == null) return null;
        return typeof kids === "string" ? (
          <AsText style={menuItemLabel()}>{kids}</AsText>
        ) : (
          <View style={{ flexGrow: 1, flexShrink: 1 }}>{kids}</View>
        );
      })()}
      <Icon icon={ChevronRight} size={trailingIconSize} tint={colors.mutedForeground} />
    </SubmenuRowFrame>
  );
}

export function SubmenuBack(props: Omit<ViewProps, "children"> & { label: string }) {
  const [, rest] = split(props, ["label", "class", "style"]);
  const look = menuItemLook({ style: { gap: 6 } });
  return (
    <View
      {...rest}
      class={joinClass(look.class, props.class)}
      activeStyle={[look.activeStyle, props.activeStyle ?? null]}
      style={[look.style, props.style ?? null]}
    >
      <Icon icon={ChevronLeft} size={14} tint={colors.primary} />
      <Text
        class={joinClass("text-primary", weightClass(font.weight("title")))}
        style={{ fontSize: menuItemSize.font }}
      >
        {props.label}
      </Text>
    </View>
  );
}

export function Menu(props: MenuProps) {
  const state = createOpenState<OpenChangeReason>({
    get open() {
      return props.open;
    },
    defaultOpen: props.defaultOpen,
    onOpenChange: props.onOpenChange,
  });
  const triggerSlot = createSlot<JSX.Element>();
  return (
    <MenuContext.Provider
      value={{
        ...state,
        trigger: triggerSlot,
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
    </MenuContext.Provider>
  );
}

export function MenuTrigger(props: MenuTriggerProps) {
  const ctx = useMenu();

  ctx.trigger.set(popupTriggerButton(props, () => ctx.open()));

  return null;
}

export function MenuContent(props: MenuContentProps) {
  const ctx = useMenu();
  const [, rest] = split(props, [
    "children",
    "class",
    "popupStyle",
    "backdropStyle",
    "popupStartingStyle",
    "side",
    "align",
    "sideOffset",
    "collisionPadding",
  ]);
  const chrome = menuPopup({
    get side() {
      return props.side ?? "bottom";
    },
    get minWidth() {
      return props.minWidth;
    },
  });
  return (
    <BaseMenu
      {...rest}
      open={ctx.open()}
      trigger={ctx.trigger.get() ?? <View />}
      placement={props.side ?? "bottom"}
      align={props.align ?? "start"}
      offset={props.sideOffset ?? 4}
      margin={props.collisionPadding}
      onOpenChange={({ open, reason }) => ctx.setOpen(open, { reason })}
      onOpen={ctx.onOpen}
      onClose={ctx.onClose}
      onCancel={ctx.onCancel}
      popupClass={props.class}
      popupStyle={[chrome.popupStyle, props.popupStyle ?? null]}
      backdropStyle={[chrome.backdropStyle, props.backdropStyle ?? null]}
      popupStartingStyle={
        props.popupStartingStyle !== undefined
          ? props.popupStartingStyle
          : chrome.popupStartingStyle
      }
    >
      {props.children}
    </BaseMenu>
  );
}

export function MenuItem(props: MenuItemProps) {
  const [, rest] = split(props, [
    "children",
    "inset",
    "icon",
    "description",
    "indicator",
    "class",
    "style",
    "hoverStyle",
    "focusStyle",
    "activeStyle",
    "disabledStyle",
    "onSelect",
  ]);
  const look = menuItemLook({ inset: props.inset });
  return (
    <BaseMenuItem
      {...rest}
      onSelect={() => props.onSelect?.(baseChange())}

      indicatorClass={
        props.checked != null
          ? joinClass(menuIndicator, props.indicatorClass)
          : props.indicatorClass
      }
      indicator={
        props.indicator ??
        (props.checked != null ? (
          <MenuMark size={trailingIconSize} tint={colors.primary} />
        ) : undefined)
      }
      class={joinClass(look.class, props.class)}
      style={[look.style, props.checked != null ? { flexDirection: "row-reverse" } : null, props.style ?? null]}

      hoverStyle={[look.hoverStyle, props.hoverStyle ?? null]}
      focusStyle={props.focusStyle}
      activeStyle={[look.activeStyle, props.activeStyle ?? null]}
      disabledStyle={props.disabledStyle}
    >
      {menuItemContent(props)}
    </BaseMenuItem>
  );
}

function menuItemContent(props: MenuItemProps) {
  const kids = props.children;
  const destructive = { destructive: props.destructive };
  if (
    !(typeof kids === "string" || kids == null) ||
    (!props.icon && props.description === undefined)
  ) {
    return <AsText style={menuItemLabel()}>{kids}</AsText>;
  }
  return (
    <>
      {props.icon ? (
        <Icon icon={props.icon} {...menuItemGlyph(destructive)} class={tintClass(props.class)} />
      ) : null}
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text style={menuItemLabel()}>{kids}</Text>
        {props.description
          ? (() => {
              const note = menuItemNote(destructive);
              return (
                <Text class={note.class} style={note.style}>
                  {props.description}
                </Text>
              );
            })()
          : null}
      </View>
    </>
  );
}

export function MenuCheckboxItem(props: MenuCheckboxItemProps) {
  const [, rest] = split(props, ["checked"]);
  return <MenuItem {...rest} checked={props.checked ?? false} />;
}

export function MenuRadioItem(props: MenuRadioItemProps) {
  const [, rest] = split(props, ["checked"]);
  return <MenuItem {...rest} role="menuitemradio" checked={props.checked ?? false} />;
}

export function MenuSeparator(props: MenuSeparatorProps = {}) {
  const [, rest] = split(props, ["class", "style"]);
  const look = menuSeparator();
  return (
    <BaseMenuSeparator
      {...rest}
      class={joinClass(look.class, props.class)}
      style={[look.rest, props.style ?? null]}
    />
  );
}

export function MenuSub(props: MenuSubProps) {
  const triggerSlot = createSlot<JSX.Element>();
  const label: { value?: string } = {};
  return (
    <SubContext.Provider
      value={{
        trigger: triggerSlot,
        label,
        get disabled() {
          return props.disabled;
        },
      }}
    >
      {props.children}
    </SubContext.Provider>
  );
}

export function MenuSubTrigger(props: MenuSubTriggerProps) {
  const ctx = SubContext();
  if (!ctx) throw new Error("MenuSubTrigger must be used within <MenuSub>");
  const kids = props.children;
  const disabled = Boolean(props.disabled ?? ctx.disabled);
  ctx.label.value = typeof kids === "string" ? kids : undefined;
  ctx.trigger.set(<SubmenuRow {...props} disabled={disabled} />);
  return null;
}

export function MenuSubContent(props: MenuSubContentProps) {
  const ctx = SubContext();
  if (!ctx) throw new Error("MenuSubContent must be used within <MenuSub>");
  const [, rest] = split(props, ["children", "disabled", "back", "sideOffset"]);
  const trigger = ctx.trigger.get() ?? <View />;
  const name = ctx.label.value;
  const back =
    props.back !== undefined ? (
      props.back
    ) : !pointer && name ? (
      <SubmenuBack label={name} />
    ) : undefined;
  return (
    <BaseSubmenu
      {...rest}
      disabled={props.disabled ?? ctx.disabled}
      trigger={trigger}
      back={back}
      offset={props.sideOffset}
    >
      {props.children}
    </BaseSubmenu>
  );
}

export function menuIsPopup(): boolean {
  return (
    pointer ||
    (platform.os === "ios" &&
      platform.idiom === "pad" &&
      !platform.catalyst &&
      horizontalSizeClass() === "regular")
  );
}

export const menuItemSize: MenuItemDimensions = {
  get height() {
    return pointer ? controlHeight.sm : controlHeight.md;
  },
  get font() {
    return font.size(pointer ? "detail" : "body");
  },
  get note() {
    return font.size("detail");
  },
  get icon() {
    return iconSize.md;
  },
};

export const menuHighlight = (): ViewStyle => ({ backgroundColor: control("list").hover });

export function menuItemLook(o?: MenuItemLookOptions) {
  return menuRowLook(o, feedback.disabled.contentOpacity);
}

function menuRowLook(o: MenuItemLookOptions | undefined, fade: number) {
  const row = lookClasses(menuRow(o));

  const hoverInk = () => pairedInk(control("list").hover, "accent");
  return {
    get class(): string {
      return [
        "group text-popover-foreground data-destructive:text-destructive",
        row.class,
        fillInkClass(hoverInk(), "focus"),
        fillInkClass(hoverInk(), "hover"),
        lookClasses(menuHighlight(), "focus").class,
        lookClasses(menuHighlight(), "hover").class,
        lookClasses(menuPressed(), "active").class,
        lookClasses({ opacity: fade }, "disabled").class,
      ]
        .filter(Boolean)
        .join(" ");
    },
    get style(): ViewStyle {
      return row.rest ?? {};
    },
    get hoverStyle(): ViewStyle | undefined {
      return lookClasses(menuHighlight()).rest;
    },
    get activeStyle(): ViewStyle | undefined {
      return lookClasses(menuPressed()).rest;
    },
  };
}

function menuRow(o?: MenuItemLookOptions): ViewStyle {
  return {
    flexDirection: "row",
    alignItems: "center",
    gap: ROW_GAP,
    minHeight: menuItemSize.height,
    paddingVertical: rowVerticalPad(),
    paddingHorizontal: itemSpacing.pad,
    ...(o?.inset ? { paddingStart: itemSpacing.pad + leadingIconRoom() } : {}),
    ...rounded(itemRadius()),
    ...o?.style,
  };
}

export function menuItemLabel(): TextStyle {
  return {
    numberOfLines: 1,
    flexGrow: 1,
    flexShrink: 0,
    fontSize: menuItemSize.font,
  };
}

export function menuItemNote(o?: MenuItemTextOptions): { class: string; style: TextStyle } {
  return {
    class: o?.destructive ? "text-destructive" : "text-muted-foreground",
    style: { fontSize: menuItemSize.note },
  };
}

export function menuItemGlyph(o?: MenuItemTextOptions) {
  return {
    size: menuItemSize.icon,
    get tint() {
      return o?.destructive ? colors.destructive : colors.mutedForeground;
    },
  };
}

export function menuPopup(o?: MenuPopupOptions) {
  return {
    get popupStyle(): ViewStyle {
      if (menuIsPopup()) {
        return {
          ...popupSurface(),
          ...listPadding(),
          minWidth: o?.minWidth ?? 0,
          ...popInStyles(o?.side).style,
        };
      }
      const modal = surface("modal");
      return {
        ...modal.style,
        borderTopWidth: surfaceBorderWidth(modal.style.borderColor as string | undefined),
        borderTopLeftRadius: shape.modal,
        borderTopRightRadius: shape.modal,
        ...cornerCurve,
        ...listPadding(),
        paddingBottom: "calc(env(safe-area-inset-bottom) + 8px)",
      };
    },
    get popupStartingStyle(): ViewStyle | undefined {
      return menuIsPopup() ? popInStyles(o?.side).starting : undefined;
    },
    get backdropStyle(): ViewStyle {
      return backdrop();
    },
  };
}

function menuSeparator() {
  return lookClasses({
    flexShrink: 0,
    backgroundColor: colors.line,
    height: stroke.hairline,
    marginTop: 4,
    marginBottom: 5,
    marginHorizontal: itemSpacing.inset,
  });
}

const ROW_GAP = 8;

const leadingIconRoom = () => menuItemSize.icon + ROW_GAP;

const menuPressed = (): ViewStyle => {
  if (feedback.pressOverlay > 0) return feedback.press("surface").activeStyle;
  return feedback.press("ghost", { ink: "foreground" }).activeStyle;
};

const trailingIconSize = pointer ? 12 : 14;

function SubmenuRowFrame(
  props: Omit<ViewProps, "children"> & {
    disabled?: boolean;
    inset?: boolean;
    children?: JSX.Element;
  },
) {
  const [, rest] = split(props, ["disabled", "inset", "class", "style", "children"]);
  const look = menuRowLook({ inset: props.inset }, feedback.disabled.triggerOpacity);
  return (
    <View
      {...rest}

      disabled={props.disabled}
      class={joinClass(look.class, props.class)}
      hoverStyle={[look.hoverStyle, props.hoverStyle ?? null]}
      focusStyle={props.focusStyle}
      activeStyle={[look.activeStyle, props.activeStyle ?? null]}
      disabledStyle={props.disabledStyle}
      style={[look.style, props.style ?? null]}
    >
      {props.children ?? <View />}
    </View>
  );
}

type MenuContextValue = OpenState<OpenChangeReason> & {
  trigger: Slot<JSX.Element>;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
};

const MenuContext = context<MenuContextValue | null>(null);

function useMenu() {
  const ctx = MenuContext();
  if (!ctx) throw new Error("Menu parts must be used within <Menu>");
  return ctx;
}

type SubContextValue = {
  trigger: Slot<JSX.Element>;
  label: { value?: string };
  disabled?: boolean;
};
const SubContext = context<SubContextValue | null>(null);
