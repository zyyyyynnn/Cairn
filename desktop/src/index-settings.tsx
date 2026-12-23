import { cleanup, computed, effect, signal, untracked } from "nsh";
import type { IndexChange, IndexClient, IndexOutcome, IndexSettings } from "cairn-native";
import { MenuCheckboxItem, MenuItem, MenuSeparator, MenuSub, MenuSubContent, MenuSubTrigger } from "../components/ui/menu";
import { tooltipBubble } from "../components/ui/tooltip";
import type { Confirmation } from "../components/panel";
import type { WindowPreferences } from "./preferences";

type Label = WindowPreferences["label"];
type State =
  | { kind: "idle" | "reading" | "unavailable" | "closed" }
  | { kind: "ready" | "saving"; values: IndexSettings };

const failures: Record<Exclude<IndexOutcome, "applied">, string> = {
  conflict: "service_config_conflict_title", unauthorized: "service_unauthorized_title",
  unreachable: "service_unreachable_title", failed: "index_change_failed",
};

export function createIndexSettings(client: Pick<IndexClient, "settings" | "changeSettings">,
  open: () => boolean, label: Label, report: (message: string) => void) {
  const state = signal<State>({ kind: "idle" });
  const revision = signal(0);
  const values = computed(() => {
    const current = state();
    return "values" in current ? current.values : undefined;
  });
  cleanup(() => state.set({ kind: "closed" }));

  async function read() {
    const current = state();
    if (current.kind === "closed" || current.kind === "reading" || current.kind === "saving") return;
    state.set({ kind: "reading" });
    try {
      const settings = await client.settings();
      if (state().kind === "reading") state.set({ kind: "ready", values: settings });
    } catch (error) {
      if (state().kind !== "reading") return;
      console.warn(label("index_read_failed"), String(error));
      state.set({ kind: "unavailable" });
    }
  }
  effect(() => { if (open()) untracked(() => void read()); });

  async function apply(change: IndexChange) {
    const current = state();
    if (current.kind !== "ready") throw label("index_read_failed");
    state.set({ kind: "saving", values: current.values });
    try {
      const outcome = await client.changeSettings(change);
      if (outcome !== "applied") {
        throw label(outcome === "failed" && change === "clearContent" ? "index_clear_failed" : failures[outcome]);
      }
      if (state().kind !== "closed") revision.set(revision() + 1);
    } finally {
      if (state().kind !== "closed") {
        state.set({ kind: "idle" });
        if (open()) void read();
      }
    }
  }

  function toggle(change: IndexChange) {
    if (state().kind !== "ready") return;
    void apply(change).catch(error => {
      if (state().kind !== "closed") report(String(error));
    });
  }
  function clear(): Confirmation {
    return {
      title: label("index_clear"), description: label("index_clear_description"),
      action: label("index_clear_confirm_action"), destructive: true, apply: () => apply("clearContent"),
    };
  }
  return { state, revision, read, values, toggle, clear };
}

export type IndexControls = ReturnType<typeof createIndexSettings>;

export function IndexSettingsMenu(props: { controls: IndexControls; label: Label; confirm: (request: Confirmation) => void }) {
  const { state, values, toggle, clear, read } = props.controls;
  const ready = () => state().kind === "ready";
  const blockedReason = () => {
    const kind = state().kind;
    if (kind === "saving") return props.label("index_settings_saving");
    if (kind === "ready" || kind === "unavailable" || kind === "closed") return undefined;
    return props.label("index_settings_loading");
  };
  return <MenuSub>
    <MenuSubTrigger testID="brand-index">{props.label("settings_index")}</MenuSubTrigger>
    <MenuSubContent>
      <If when={state().kind === "unavailable"} else={<>
        <MenuCheckboxItem testID="index-content" disabled={!ready()} checked={values()?.content}
          accessibilityDescription={blockedReason()} tooltip={blockedReason() ? tooltipBubble(blockedReason()!) : undefined}
          onSelect={() => toggle(values()?.content ? "disableContent" : "enableContent")}>
          {props.label("settings_content_index")}
        </MenuCheckboxItem>
        <MenuCheckboxItem testID="index-property" disabled={!ready()} checked={values()?.property}
          accessibilityDescription={blockedReason()} tooltip={blockedReason() ? tooltipBubble(blockedReason()!) : undefined}
          onSelect={() => toggle(values()?.property ? "disableProperty" : "enableProperty")}>
          {props.label("settings_property_index")}
        </MenuCheckboxItem>
        <MenuSeparator />
        <MenuItem testID="index-clear" disabled={!ready()}
          accessibilityDescription={blockedReason()} tooltip={blockedReason() ? tooltipBubble(blockedReason()!) : undefined}
          onSelect={() => props.confirm(clear())}>
          {props.label("menu_clear_content_index")}
        </MenuItem>
      </>}>
        <MenuItem testID="index-retry" closeOnSelect={false} onSelect={read}>
          {props.label("index_read_failed") + " · " + props.label("index_status_retry")}
        </MenuItem>
      </If>
    </MenuSubContent>
  </MenuSub>;
}
