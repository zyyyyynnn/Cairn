import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { Icon } from "nsh-icon";
import { feedback } from "../lib/ui/theme";
import type { SearchMetrics } from "../lib/shell-layout";
import { fadeTiming } from "../lib/shell-motion";

export function LocationButton(props: {
  metrics: SearchMetrics; label: string; icon: string; selected: boolean; testID: string; onPress: () => void;
}) {
  return <View>
    <View accessible={false} class="rounded bg-accent" style={{ position: "absolute", top: 0, bottom: 0, left: 0, right: 0,
      pointerEvents: "none", opacity: props.selected ? 1 : 0, transitionProperty: "opacity",
      transitionDuration: fadeTiming().duration, transitionTimingFunction: "ease-out" }} />
    <Button testID={props.testID} selected={props.selected} accessibilityLabel={props.label} onPress={props.onPress}
      hoverStyle={props.selected ? undefined : feedback.hoverStyle()} activeStyle={feedback.press("ghost").activeStyle}
      focusVisibleStyle={props.selected ? feedback.focusRing() : feedback.hoverStyle()}
      class="flex-row items-center justify-start px-2 rounded text-foreground" style={{ height: props.metrics.row, gap: props.metrics.gap }}>
      <Icon icon={props.icon} size={props.metrics.icon} class="text-foreground" />
      <Text class="text-foreground" style={{ fontSize: props.metrics.label,
        fontWeight: props.selected ? "500" : "400" }}>{props.label}</Text>
    </Button>
  </View>;
}
