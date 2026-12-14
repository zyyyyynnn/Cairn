// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, StyleProp, ViewStyle } from "nsh";
import { computed, context, signal, split, Text, View } from "nsh";
import {
  Tab as BaseTab,
  Tabs as BaseTabs,
  type TabProps as BaseTabProps,
  type TabsProps as BaseTabsProps,
} from "nsh/base";

import {
  CAPSULE_RADIUS,
  colors,
  control,
  controlHeight,
  feedback,
  follow,
  font,
  motion,
  rounded,
  shape,
  stroke,
  surface,
  terminal,
} from "../../lib/ui/theme";
import { disabledStyle } from "../../lib/ui/feedback";
import { selectionHaptic } from "../../lib/ui/haptics";
import { Icon, type IconSource } from "../../lib/ui/icons";
import { inkClass, joinClass, lookClasses, tintClass, weightClass } from "../../lib/ui/look";
import { motionClass } from "../../lib/ui/motion";
import { controlSize } from "../../lib/ui/sizes";
import type { ChangeDetails } from "../../lib/ui/state";
import { type Live, partTestID, pointer, read } from "../../lib/ui/utils";

export type TabsListVariant = "default" | "line";

export type TabsSize = "sm" | "default";

export type TabsProps = {
  value?: string;
  defaultValue?: string;
  onValueChange?: (value: string, details: ChangeDetails) => void;
  orientation?: "horizontal" | "vertical";
  children?: JSX.Element;
  class?: string | null;
  classList?: Record<string, boolean | null | undefined>;
  style?: StyleProp<ViewStyle>;
};

export type TabsListProps = BaseTabsProps & {
  variant?: TabsListVariant;
  showIndicator?: boolean;
  size?: TabsSize;
  fill?: Live<boolean>;
  ruleClass?: string | null;
};

export type TabsTriggerProps = Omit<BaseTabProps, "selected" | "children"> & {
  value: string;
  count?: number;
  countClass?: string | null;
  icon?: IconSource;
  children?: string | JSX.Element;
};

export function Tabs(props: TabsProps) {
  const [, rest] = split(props, [
    "value",
    "defaultValue",
    "onValueChange",
    "orientation",
    "children",
    "class",
    "classList",
    "style",
  ]);
  const uncontrolled = signal(props.value ?? props.defaultValue ?? "");
  const value = () => (props.value != null ? props.value : uncontrolled());
  const orientation = () => props.orientation ?? "horizontal";

  return (
    <TabsContext.Provider
      value={{
        value,
        orientation,
        change: (next, details) => {
          if (props.value == null) uncontrolled.set(next);
          props.onValueChange?.(next, details);
        },
      }}
    >
      <View
        {...rest}
        class={joinClass(undefined, props.class)}
        classList={props.classList}
        style={[
          {
            flexDirection: orientation() === "vertical" ? "row" : "column",
            alignItems: "stretch",
            gap: 8,
          },
          props.style ?? null,
        ]}
      >
        {props.children}
      </View>
    </TabsContext.Provider>
  );
}

export function TabsList(props: TabsListProps) {
  const ctx = useTabs();
  const [, rest] = split(props, [
    "variant",
    "size",
    "fill",
    "class",
    "classList",
    "style",
    "indicatorClass",
    "indicatorStyle",
    "showIndicator",
    "ruleClass",
    "children",
  ]);
  const variant = () => props.variant ?? "default";

  const size = (): TabsSize => (variant() === "line" ? "default" : (props.size ?? "default"));
  const orientation = (): "horizontal" | "vertical" => ctx?.orientation() ?? "horizontal";
  const look = computed(() => listLook(variant(), size(), () => !!props.fill, orientation));

  const underline = computed(() => underlineTabsLook({ orientation }));

  const list = (
    <ListVariantContext.Provider value={variant}>
      <SizeContext.Provider value={size}>
        <FillContext.Provider value={() => !!props.fill}>
          <BaseTabs
            {...rest}
            orientation={props.orientation ?? orientation()}
            testID={props.testID}
            class={joinClass(look().class, props.class)}
            classList={props.classList}
            indicatorClass={props.showIndicator === false ? undefined : joinClass(look().indicatorClass, props.indicatorClass)}
            indicatorStyle={props.showIndicator === false ? undefined : [look().indicatorStyle, props.indicatorStyle ?? null]}
            style={[look().style, props.style ?? null]}
          >
            {props.children}
          </BaseTabs>
        </FillContext.Provider>
      </SizeContext.Provider>
    </ListVariantContext.Provider>
  );

  return (
    <If when={variant() === "line"} else={list}>
      <View style={{ alignSelf: "stretch" }}>
        <View
          testID={partTestID(props.testID, "rule")}
          class={joinClass(underline().ruleClass, props.ruleClass)}
          style={underline().ruleStyle}
        />
        {list}
      </View>
    </If>
  );
}

export function TabsTrigger(props: TabsTriggerProps) {
  const ctx = useTabs();
  const variant = ListVariantContext();
  const size = SizeContext();
  const fill = FillContext();

  const kids = props.children;
  const [, rest] = split(props, [
    "value",
    "count",
    "countClass",
    "children",
    "class",
    "classList",
    "style",
    "hoverStyle",
    "activeStyle",
    "focusVisibleStyle",
    "disabledStyle",
    "selectedStyle",
    "hitSlop",
    "onPress",
  ]);
  const orientation = (): "horizontal" | "vertical" => ctx?.orientation() ?? "horizontal";

  const iconOnly = kids === undefined && props.icon !== undefined;
  const look = computed(() => listLook(variant(), size(), fill, orientation));
  const selected = () => (ctx ? ctx.value() === props.value : false);
  const tab = computed(() =>
    look().tab(
      {
        selected: () => selected(),
        disabled: () => !!props.disabled,
      },
      iconOnly,
    ),
  );

  const drawn = (
    <TabWeightContext.Provider value={true}>
      <BaseTab
        {...rest}
        selected={selected()}
        onPress={() => {
          if (!props.disabled && !selected()) selectionHaptic();
          ctx?.change(props.value, { reason: "item-press" });
          props.onPress?.();
        }}
        class={joinClass(tab().class, props.class)}
        classList={props.classList}
        style={[tab().style, props.style ?? null]}
        hoverStyle={[tab().hoverStyle ?? null, props.hoverStyle ?? null]}
        activeStyle={[tab().activeStyle ?? null, props.activeStyle ?? null]}
        focusVisibleStyle={[tab().focusVisibleStyle, props.focusVisibleStyle ?? null]}

        disabledStyle={props.disabledStyle}
        selectedStyle={props.selectedStyle}
        hitSlop={props.hitSlop ?? tab().hitSlop}
      >
        {typeof kids === "string" || iconOnly ? (
          <TabTitle
            name={typeof kids === "string" ? kids : undefined}
            icon={props.icon}
            count={props.count}
            countClass={props.countClass}
            selected={selected()}
          />
        ) : (
          kids
        )}
      </BaseTab>
    </TabWeightContext.Provider>
  );

  return drawn;
}

const TAB_ICON = 14;

export const TAB_ICON_ROOM = TAB_ICON + 6;

export function TabTitle(props: {
  name?: string;
  selected: boolean;
  count?: number;
  icon?: IconSource;
  underline?: boolean;
  onWidth?: (bare: number) => void;
  class?: string;
  classList?: Record<string, boolean | null | undefined>;
  countClass?: string | null;
  style?: StyleProp<ViewStyle>;
}) {
  const on = follow(() => (props.selected ? 1 : 0), motion.default);
  const size = SizeContext();

  const tabWeight = TabWeightContext();
  const stateWeight = (): string | undefined =>
    props.selected && control("tabs").selectedWeight
      ? weightClass(control("tabs").selectedWeight)
      : undefined;
  const ownWeight = (): string | undefined =>
    tabWeight ? undefined : (stateWeight() ?? weightClass(font.weight("label")));

  const listVariant = ListVariantContext();
  const chosenInk = () =>
    listVariant() === "line" || props.underline ? colors.primary : colors.foreground;
  const away = on.interpolate({ inputRange: [0, 1], outputRange: [1, 0] });

  const countLook = () => {
    const face: ViewStyle = {
      ...rounded(shape.control),
      backgroundColor: surface("inset").style.backgroundColor,
      borderWidth: stroke.control,
      borderColor: colors.line,
    };
    return {
      get class(): string {
        return joinClass(
          [lookClasses(face).class, inkClass(colors.mutedForeground)].filter(Boolean).join(" "),
          props.countClass,
        );
      },
      get style(): ViewStyle {
        return {
          minWidth: 18,
          height: 16,
          paddingHorizontal: 5,
          alignItems: "center",
          justifyContent: "center",
          ...lookClasses(face).rest,
        };
      },
    };
  };
  return (
    <View
      class={joinClass(
        [
          props.underline && terminal && props.selected ? "underline" : "",
          ownWeight(),
        ]
          .filter(Boolean)
          .join(" "),
        props.class,
      )}
      classList={props.classList}
      onLayout={({ bounds }) =>
        props.onWidth?.(bounds.size.width - (props.icon ? TAB_ICON_ROOM : 0))
      }
      style={[
        { flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 },
        props.style ?? null,
      ]}
    >
      <If when={props.icon}>
        <View style={{ width: TAB_ICON, height: TAB_ICON }}>
          <View style={{ position: "absolute", opacity: away }}>
            <Icon
              icon={props.icon!}
              size={TAB_ICON}
              tint={colors.mutedForeground}
              class={tintClass(props.class)}
            />
          </View>
          <View style={{ position: "absolute", opacity: on }}>
            <Icon
              icon={props.icon!}
              size={TAB_ICON}
              tint={chosenInk()}
              class={tintClass(props.class)}
            />
          </View>
        </View>
      </If>
      <If when={!!props.name}>
        <Text

          class={motionClass("colors")}

          maxFontSizeMultiplier={1.2}
          style={{
            numberOfLines: 1,
            fontSize: size() === "sm" ? 12 : 13,
          }}
        >
          {props.name}
        </Text>
      </If>
      <If when={props.count !== undefined}>
        <View class={countLook().class} style={countLook().style}>
          <Text
            maxFontSizeMultiplier={1.2}
            style={{
              fontSize: 10,
              fontWeight: font.weight("title"),
              fontVariant: ["tabular-nums"],
            }}
          >
            {props.count}
          </Text>
        </View>
      </If>
    </View>
  );
}

interface TabState {
  selected: Live<boolean | undefined>;
  disabled?: Live<boolean | undefined>;
}

interface TabLook {
  readonly class: string;
  readonly style: ViewStyle;
  readonly hoverStyle: ViewStyle | undefined;
  readonly activeStyle?: ViewStyle;
  readonly focusVisibleStyle: ViewStyle;
  readonly hitSlop?: { top: number; bottom: number };
}

interface TabsLookOptions {
  size?: Live<TabsSize>;
  fill?: Live<boolean>;
  orientation?: Live<"horizontal" | "vertical">;
}

function tabsLook(o?: TabsLookOptions) {
  const small = () => read(o?.size) === "sm";
  const spread = () => !pointer || !!read(o?.fill);
  const vertical = () => read(o?.orientation) === "vertical";

  const inset = () => (small() ? 2 : 3);

  const height = () => (small() ? controlHeight.sm : controlSize.tabs);
  const pill = () => control("tabs").track.corner === CAPSULE_RADIUS;
  const plateHeight = () => height() - inset() * 2;
  const radius = () => {
    const c = control("tabs").track.corner;
    return c === CAPSULE_RADIUS ? height() / 2 : c;
  };
  const corners = (step = 0) => rounded(radius(), step);
  const indicator = () => control("tabs").indicator;
  const plate = () => indicator().style;
  const plateBorderWidth = () => {
    const edge = plate().borderColor;
    return edge === undefined || edge === "transparent" ? 0 : stroke.control;
  };

  const trackFace = (): ViewStyle => ({ ...corners(), ...control("tabs").track.style });

  const plateFace = (): ViewStyle => ({
    ...corners(inset()),
    borderWidth: plateBorderWidth(),
    borderColor: "transparent",
    ...plate(),
  });
  return {
    get class(): string {
      return lookClasses(trackFace()).class;
    },
    get style(): ViewStyle {
      const column = vertical();
      return {
        ...(column ? {} : { height: height() }),
        flexDirection: column ? "column" : "row",
        alignSelf: spread() ? "stretch" : "flex-start",
        gap: 2,
        padding: inset(),
        ...lookClasses(trackFace()).rest,
      };
    },
    get indicatorClass(): string {
      return lookClasses(plateFace()).class;
    },
    get indicatorStyle(): ViewStyle {
      return {
        ...(vertical() ? { start: inset(), end: inset() } : { top: inset(), bottom: inset() }),
        ...lookClasses(plateFace()).rest,
      };
    },
    tab(state: TabState, iconOnly?: boolean): TabLook {
      const face = (): ViewStyle => ({
        ...corners(inset()),
        borderWidth: plateBorderWidth(),
        borderColor: "transparent",
      });
      return {
        get class(): string {
          return [
            lookClasses(face()).class,
            inkClass(colors.mutedForeground),
            inkClass(colors.foreground, "selected"),
            weightClass(font.weight("label")),
            control("tabs").selectedWeight
              ? weightClass(control("tabs").selectedWeight, "selected")
              : "",
            lookClasses(hoverOf(state), "hover").class,
            lookClasses(disabledStyle(), "disabled").class,
          ]
            .filter(Boolean)
            .join(" ");
        },
        get style(): ViewStyle {
          return {
            flexDirection: "row",
            alignItems: "center",
            justifyContent: vertical() ? "flex-start" : "center",
            gap: 5,

            ...(vertical()
              ? { alignSelf: "stretch", flexShrink: 0, height: height(), paddingHorizontal: 8 }
              : {
                  ...(spread() ? { flex: 1 } : { flexShrink: 0 }),

                  ...(pill() || iconOnly ? { minWidth: plateHeight() } : {}),

                  ...(iconOnly
                    ? { paddingHorizontal: 0 }
                    : {
                        paddingHorizontal: pill() ? (small() ? 10 : 12) : spread() ? 8 : 10,
                      }),
                }),
            ...lookClasses(face()).rest,
          };
        },
        get hitSlop() {
          if (vertical()) return undefined;
          const slop = feedback.touchSlop(height());
          return slop === undefined ? undefined : { top: slop, bottom: slop };
        },
        get hoverStyle() {
          return lookClasses(hoverOf(state)).rest;
        },
        get focusVisibleStyle() {
          return feedback.focusRing();
        },
      };
    },
  };
}

function underlineTabsLook(o?: { orientation?: Live<"horizontal" | "vertical"> }) {
  const vertical = () => read(o?.orientation) === "vertical";

  const line = (): ViewStyle => ({ borderRadius: TAB_LINE / 2, backgroundColor: colors.primary });
  const rule = (): ViewStyle => ({ backgroundColor: colors.line });
  return {
    get class(): string {
      return "";
    },
    get style(): ViewStyle {
      return vertical()
        ? { flexDirection: "column", alignItems: "flex-start", gap: 2, paddingStart: 3 }
        : { flexDirection: "row", gap: 2, paddingTop: 3 };
    },
    get indicatorClass(): string {
      return lookClasses(line()).class;
    },
    get indicatorStyle(): ViewStyle {
      return vertical()
        ? { start: 0, width: TAB_LINE, ...lookClasses(line()).rest }
        : { bottom: 0, height: TAB_LINE, ...lookClasses(line()).rest };
    },
    get ruleClass(): string {
      return lookClasses(rule()).class;
    },
    get ruleStyle(): ViewStyle {
      return vertical()
        ? {
            pointerEvents: "none",
            position: "absolute",
            top: 0,
            bottom: 0,
            start: 0,
            width: stroke.hairline,
          }
        : {
            pointerEvents: "none",
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 0,
            height: stroke.hairline,
          };
    },
    tab(state: TabState, iconOnly?: boolean): TabLook {
      const face = (): ViewStyle => ({
        ...rounded(shape.control),
        borderWidth: stroke.control,
        borderColor: "transparent",
      });
      return {
        get class(): string {
          return [
            lookClasses(face()).class,
            inkClass(colors.mutedForeground),
            inkClass(colors.primary, "selected"),
            weightClass(font.weight("label")),
            control("tabs").selectedWeight
              ? weightClass(control("tabs").selectedWeight, "selected")
              : "",
            lookClasses(hoverOf(state), "hover").class,
            lookClasses(pressed(), "active").class,
            lookClasses(disabledStyle(), "disabled").class,
          ]
            .filter(Boolean)
            .join(" ");
        },
        get style(): ViewStyle {
          return {
            height: controlSize.tabs,

            ...(iconOnly
              ? { paddingHorizontal: 0, ...(vertical() ? {} : { minWidth: controlSize.tabs }) }
              : { paddingHorizontal: TAB_PAD }),

            ...(vertical() ? { marginStart: 4 } : { marginBottom: 4 }),
            justifyContent: "center",
            ...lookClasses(face()).rest,
          };
        },
        get hoverStyle() {
          return lookClasses(hoverOf(state)).rest;
        },
        get activeStyle(): ViewStyle | undefined {
          return lookClasses(pressed()).rest;
        },
        get focusVisibleStyle() {
          return feedback.focusRing();
        },
      };
    },
  };
}

const pressed = (): ViewStyle => ({ opacity: feedback.passive.pressedOpacity });

const hoverOf = (state: TabState) =>
  read(state.selected) || read(state.disabled) ? undefined : feedback.hoverStyle();

const TAB_PAD = 8;

const TAB_LINE = 2;

function listLook(
  variant: TabsListVariant,
  size: TabsSize,
  fill: Live<boolean> | undefined,
  orientation: Live<"horizontal" | "vertical">,
) {
  return variant === "line"
    ? underlineTabsLook({ orientation })
    : tabsLook({ size, fill, orientation });
}

type TabsContextValue = {
  value: () => string;
  change: (value: string, details: ChangeDetails) => void;
  orientation: () => "horizontal" | "vertical";
};

const TabsContext = context<TabsContextValue | null>(null);
const ListVariantContext = context<() => TabsListVariant>(() => "default");
const SizeContext = context<() => TabsSize>(() => "default");
const FillContext = context<() => boolean>(() => false);

const TabWeightContext = context(false);

function useTabs() {
  return TabsContext();
}
