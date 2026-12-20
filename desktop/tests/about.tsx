import { host, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { Locale, type DownloadProgress, type UpdateReport } from "cairn-native";
import { Button } from "../components/ui/button";
import { AboutPanel } from "../src/about-panel";
import { createUpdates, type Updater } from "../src/updates";

type Command = "checkPackage" | "checkApp" | "downloadPackage" | "downloadApp" | "installApp" | "restart";

type Pending = {
  resolve: (value: never) => void;
  reject: (reason: unknown) => void;
  progress?: (value: never) => void;
};

mount(() => <Window id="main" title="Cairn">{() => {
  const language = host.params.language === "en-US" ? "en-US" : "zh-CN";
  const opened = signal(true);
  const actions = signal<string[]>([]);
  const scripted = new Map<string, unknown>();
  const pending = new Map<Command, Pending>();
  const log = (name: string) => actions.set([...actions(), name]);
  function pend<T>(kind: Command, progress?: (value: never) => void): Promise<T> {
    if (scripted.has(kind)) return Promise.resolve(scripted.get(kind) as T);
    return new Promise<T>((resolve, reject) => {
      if (pending.has(kind)) throw new Error("Overlapping update commands");
      pending.set(kind, { resolve: resolve as (value: never) => void, reject, progress });
    });
  }
  function resolve(kind: Command, value: unknown) {
    const waiting = pending.get(kind);
    if (waiting) { pending.delete(kind); waiting.resolve(value as never); }
  }
  function script(kind: "checkPackage" | "checkApp", value: unknown) {
    scripted.set(kind, value);
    resolve(kind, value);
  }
  const updater: Updater = {
    checkForPackage: () => { log("checkPackage"); return pend("checkPackage"); },
    checkForUpdate: () => { log("checkApp"); return pend("checkApp"); },
    downloadPackage: onProgress => {
      log("downloadPackage");
      return pend<void>("downloadPackage", onProgress as (value: never) => void);
    },
    downloadApp: progress => {
      log("downloadApp");
      return pend<UpdateReport>("downloadApp", progress as (value: never) => void);
    },
    installApp: () => { log("installApp"); return pend<UpdateReport>("installApp"); },
    restartToPackage: () => { log("restart"); return pend<void>("restart"); },
  };
  const updates = createUpdates(updater, {
    finished: status => log("finished:" + status.outcome),
    quit: () => { log("quit"); opened.set(false); },
    error: message => { throw new Error(message); },
  });
  host.on<UpdateReport>("initial", report => updates.startup(report));
  host.on<unknown>("pkg", value => script("checkPackage", value));
  host.on<unknown>("app", value => script("checkApp", value));
  host.on<DownloadProgress | { received: number; total?: number | null }>("progress", value => {
    for (const waiting of pending.values()) waiting.progress?.(value as never);
  });
  host.on<unknown>("result", value => {
    const kinds: Command[] = ["downloadApp", "installApp", "downloadPackage", "restart"];
    for (const kind of kinds) resolve(kind, value);
  });
  host.on<string>("fail", message => {
    for (const [kind, waiting] of [...pending]) {
      pending.delete(kind);
      waiting.reject(new Error(message));
      break;
    }
  });
  return <>
    <Button testID="reopen" onPress={() => opened.set(true)}>Cairn</Button>
    <Text>{actions().join(" → ")}</Text>
    <If when={opened()}><AboutPanel label={key => Locale.text(language, key)}
      updates={updates} close={() => opened.set(false)} /></If>
  </>;
}}</Window>);
