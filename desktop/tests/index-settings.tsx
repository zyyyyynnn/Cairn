import { host, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { Locale, type IndexOutcome } from "cairn-native";
import { Menu, MenuContent, MenuTrigger } from "../components/ui/menu";
import { ConfirmationPanel, type Confirmation } from "../components/panel";
import { createIndexSettings, IndexSettingsMenu } from "../src/index-settings";

mount(() => <Window id="main" title="Cairn">{() => {
  const label = (key: string) => Locale.text("zh-CN", key);
  const open = signal(false);
  const request = signal<Confirmation | null>(null);
  let selected: Confirmation | null = null;
  const failure = signal("");
  const changes = signal<string[]>([]);
  let settings = { content: true, property: false };
  let unavailable = host.params.unavailable;
  let reply: (outcome: IndexOutcome) => void;
  const controls = createIndexSettings({
    async settings() {
      if (unavailable) { unavailable = false; throw new Error("Disconnected"); }
      return settings;
    },
    changeSettings(change) {
      changes.set([...changes(), change]);
      return new Promise(resolve => { reply = resolve; });
    },
  }, open, label, error => failure.set(error));
  host.on<{ outcome: IndexOutcome; content: boolean; property: boolean }>("reply", result => {
    settings = { content: result.content, property: result.property };
    reply(result.outcome);
  });
  host.on("hide", () => request.set(null));
  host.on("restore", () => request.set(controls.clear()));
  return <>
    <Menu open={open()} onOpenChange={value => open.set(value)} onClose={() => {
      if (selected) request.set(selected);
      selected = null;
    }}>
      <MenuTrigger><Text testID="brand-menu">Cairn</Text></MenuTrigger>
      <MenuContent><IndexSettingsMenu controls={controls} label={label} confirm={item => { selected = item; }} /></MenuContent>
    </Menu>
    <Text testID="changes">{changes().join(",") || "none"}</Text>
    <Text>{"revision " + controls.revision()}</Text>
    <Text>{failure()}</Text>
    <If when={request()}>{value => <ConfirmationPanel request={value()} cancel={label("delete_confirm_cancel")}
      close={() => request.set(null)} />}</If>
  </>;
}}</Window>);
