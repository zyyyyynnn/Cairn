import { cleanup, effect, keymap, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { ToolbarInput } from "../../components/toolbar-input";
import { createSearchInputMode } from "../../src/search-input-mode";

mount(() => {
  const input = createSearchInputMode();
  const value = signal("");
  const tabs = signal(0);
  effect(() => {
    if (input.composing()) return;
    cleanup(keymap.bind("ctrl+t", () => tabs.update(count => count + 1), { when: "always" }));
  });
  return <Window id="main" title="IME composition" defaultSize={{ width: 500, height: 300 }}>
    <ToolbarInput testID="ime-input" autoFocus value={value()}
      onFocus={input.focus} onBlur={input.blur}
      onCompositionChange={({ composing }) => input.composition(composing)}
      onChange={event => value.set(event.value)} />
    <Text testID="ime-value">{"value:" + (value() || "<empty>")}</Text>
    <Text testID="ime-tabs">{"tabs:" + tabs()}</Text>
    <Text testID="ime-mode">{"mode:" + input.mode()}</Text>
  </Window>;
});
