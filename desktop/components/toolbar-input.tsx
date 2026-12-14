import { split, type InputRef } from "nsh";
import { Input, type InputProps } from "nsh/base";
import { alpha, colors } from "../lib/ui/theme";

export const toolbarSecondaryInk = () => alpha(colors.foreground, 0.64);

export function ToolbarInput(props: InputProps) {
  const [own, input] = split(props, ["style", "class", "ref", "onFocus"]);
  let field: InputRef;
  return <Input {...input} class="flex-1 min-w-0 bg-transparent text-foreground"
    ref={node => {
      field = node;
      if (typeof own.ref === "function") own.ref(node);
    }}
    onFocus={() => {
      if (input.value === "") field.setSelection(0);
      own.onFocus?.();
    }}
    style={[{ height: 26, minHeight: 0, paddingHorizontal: 0, paddingVertical: 0, borderWidth: 0,
      fontFamily: "Segoe UI", fontSize: 14, caretColor: colors.foreground, placeholderColor: toolbarSecondaryInk() }, own.style ?? null]} />;
}
