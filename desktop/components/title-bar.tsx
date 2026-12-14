import type { StyleProp, ViewStyle } from "nsh";
import { computed, split, View } from "nsh";
import { TitleBar as BaseTitleBar, type TitleBarProps as BaseTitleBarProps } from "nsh/base";
import { isAvailable } from "nsh/desktop";

import { colors, stroke, surface } from "../lib/ui/theme";
import { joinClass, lookClasses } from "../lib/ui/look";

export const TITLE_BAR_HEIGHT = 40;

export type TitleBarProps = BaseTitleBarProps & {
  contentStyle?: StyleProp<ViewStyle>;
  contentClass?: string;
};

export function TitleBar(props: TitleBarProps) {
  if (!isAvailable) return null;
  const [, rest] = split(props, ["style", "contentStyle", "contentClass", "class", "children"]);
  const look = titleBarLook;
  const root = computed(() => lookClasses(look.root()));
  const content = computed(() => lookClasses(look.content()));
  return (
    <BaseTitleBar
      {...rest}
      class={joinClass(root().class, props.class)}
      style={[root().rest, props.style ?? null]}
    >
      <View
        class={joinClass(content().class, props.contentClass)}
        style={[content().rest, props.contentStyle ?? null]}
      >
        {props.children}
      </View>
    </BaseTitleBar>
  );
}

const barPad = 12;

const titleBarLook = {
  root: (): ViewStyle => ({
    minHeight: TITLE_BAR_HEIGHT,
    flexShrink: 0,
    alignItems: "stretch",
    backgroundColor: surface("inset").style.backgroundColor,
    borderBottomWidth: stroke.hairline,
    borderBottomColor: colors.line,
  }),
  content: (): ViewStyle => ({
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: barPad,
  }),
};
