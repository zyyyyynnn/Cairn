import { host, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { Locale, type DownloadProgress, type UpdateReport } from "cairn-native";
import { Button } from "../components/ui/button";
import { AboutPanel } from "../src/about-panel";
import { createUpdates } from "../src/updates";

mount(() => <Window id="main" title="Cairn">{() => {
  const language = host.params.language === "en-US" ? "en-US" : "zh-CN";
  let immediate: UpdateReport | undefined;
  const opened = signal(true);
  const actions = signal<string[]>([]);
  let pending: { reply: (report: UpdateReport) => void; progress: (value: DownloadProgress) => void } | null = null;
  const updates = createUpdates({
    perform: (action, progress) => new Promise(reply => {
      if (pending) throw new Error("Overlapping update commands");
      actions.set([...actions(), action]);
      if (immediate) reply(immediate);
      else pending = { reply, progress };
    }),
  }, {
    finished: () => {},
    quit: () => { actions.set([...actions(), "quit"]); opened.set(false); },
    error: message => { throw new Error(message); },
  });
  host.on<{ initial?: UpdateReport; result: UpdateReport }>("instant", scenario => {
    if (scenario.initial) updates.startup(scenario.initial);
    immediate = scenario.result;
  });
  host.on<DownloadProgress>("progress", value => pending!.progress(value));
  host.on<UpdateReport>("result", report => {
    pending!.reply(report);
    pending = null;
  });
  return <>
    <Button testID="reopen" onPress={() => opened.set(true)}>Cairn</Button>
    <Text>{actions().join(" → ")}</Text>
    <If when={opened()}><AboutPanel label={key => Locale.text(language, key)}
      updates={updates} close={() => opened.set(false)} /></If>
  </>;
}}</Window>);
