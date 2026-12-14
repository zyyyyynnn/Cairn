import { cleanup, effect, reduceMotion, signal, Text, View } from "nsh";
import { windowState } from "nsh/desktop";
import { DesktopShell, type ShortcutState } from "cairn-native";
import { alpha, font, shape } from "../lib/ui/theme";

export function ShortcutHint(props: { chord: string; visible: boolean; ink: string; testID?: string }) {
  const state = signal<ShortcutState>("idle");
  effect(() => {
    if (!props.visible || !windowState()?.focused) {
      state.set("idle");
      return;
    }
    const chord = props.chord;
    const read = () => state.set(DesktopShell.shortcutState(chord));
    read();
    const timer = setInterval(read, 32);
    cleanup(() => clearInterval(timer));
  });
  const glyph = () => ({ fontSize: font.size("detail"), lineHeight: font.lineHeight("detail"), color: props.ink });
  const cap = (pressed: boolean) => ({
    minWidth: 18, height: 18, borderRadius: shape.control, backgroundColor: alpha(props.ink, 0.12),
    opacity: pressed ? 1 : 0.74,
    transform: [{ scale: pressed && !reduceMotion() ? 0.94 : 1 }],
    transitionProperty: "opacity, transform", transitionDuration: pressed ? 65 : 120,
    transitionTimingFunction: "ease-out" as const,
  });
  return <View testID={props.testID} class="flex-row items-center shrink-0" accessible
    accessibilityLabel={props.chord} style={{ pointerEvents: "none" }}>
    <Each of={props.chord.split("+")}>{(key, index) => <>
      <If when={index() > 0}><Text style={{ ...glyph(), opacity: 0.64, marginHorizontal: 2 }}>+</Text></If>
      <View class="items-center justify-center px-1" style={cap(state() === "both" || state() === (index() ? "key" : "modifier"))}>
        <Text style={glyph()}>{key()}</Text>
      </View>
    </>}</Each>
  </View>;
}
