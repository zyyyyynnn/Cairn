import { cleanup, effect, reduceMotion, signal, Text, View } from "nsh";
import { windowState } from "nsh/desktop";
import { DesktopShell, type ShortcutState } from "cairn-native";
import { alpha, font, shape } from "../lib/ui/theme";

const pollMs = 32;
const pressed = signal<ReadonlyMap<string, ShortcutState>>(new Map());
const subscribers = new Map<string, number>();
let timer: ReturnType<typeof setInterval> | undefined;
let initial: ReturnType<typeof setTimeout> | undefined;

function poll() {
  const next = new Map<string, ShortcutState>();
  for (const chord of subscribers.keys()) {
    try {
      next.set(chord, DesktopShell.shortcutState(chord));
    } catch {
      next.set(chord, "idle");
    }
  }
  const current = pressed();
  if (next.size !== current.size || [...next].some(([chord, state]) => current.get(chord) !== state)) pressed.set(next);
}

function observe(chord: string) {
  subscribers.set(chord, (subscribers.get(chord) ?? 0) + 1);
  if (timer === undefined) {
    timer = setInterval(poll, pollMs);
    initial = setTimeout(poll, 0);
  }
  return () => {
    const count = (subscribers.get(chord) ?? 1) - 1;
    if (count > 0) subscribers.set(chord, count);
    else subscribers.delete(chord);
    if (subscribers.size > 0) return;
    clearInterval(timer);
    clearTimeout(initial);
    timer = undefined;
    initial = undefined;
  };
}

export function ShortcutHint(props: { chord: string; visible: boolean; ink: string; testID?: string }) {
  const active = () => props.visible && !!windowState()?.focused;
  effect(() => {
    if (!active()) return;
    cleanup(observe(props.chord));
  });
  const state = () => active() ? pressed().get(props.chord) ?? "idle" : "idle";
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
