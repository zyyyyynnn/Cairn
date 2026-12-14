import { registerFont, signal, Text } from "nsh";
import { Brand } from "cairn-native";
import { shellLayout } from "../lib/shell-layout";

const family = signal("Cormorant");
void registerFont(Brand.wordmarkFont()).then(font => family.set(font.family));

export function Wordmark(props: { large?: boolean }) {
  return <Text class={props.large ? "text-xl font-semibold text-foreground" : "text-base font-semibold text-foreground"}
    style={{ fontFamily: family(), lineHeight: props.large ? 24 : shellLayout.titleButtonSize }}>Cairn</Text>;
}
