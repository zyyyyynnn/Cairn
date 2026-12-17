import { cleanup, computed, effect, linkedSignal, signal } from "nsh";
import type { IndexClient, VolumeIssue } from "cairn-native";
import type { SearchTab } from "./search-tab";

type Observation = { version: string; loading: boolean };

export function bindLiveIndex(index: IndexClient, active: () => SearchTab, visible: () => boolean,
  blocked: () => boolean, alert: (drive: string, issue: VolumeIssue) => void) {
  const indexed = computed(() => visible() && active().location().category !== "bin");
  const failed = signal<{ rows: ReturnType<SearchTab["rows"]> } | undefined>(undefined);
  const listeningEnabled = computed(() => {
    if (!indexed()) return false;
    const failure = failed();
    if (!failure) return true;
    const rows = active().rows();
    return rows != null && rows !== failure.rows;
  });
  const latest = linkedSignal<Observation | undefined>(() => {
    listeningEnabled();
    return undefined;
  });
  const applied = new WeakMap<SearchTab, Observation>();
  let lastRefresh = -Infinity;

  effect(() => {
    if (!listeningEnabled()) return;
    let listening = true;
    const disconnected = (reason: string) => {
      if (!listening) return;
      console.error(reason);
      failed.set({ rows: active().rows() });
    };
    const watch = index.watch((version, loading) => {
      if (listening) latest.set({ version, loading });
    }, (drive, issue) => {
      if (listening) alert(drive, issue);
    }, disconnected).catch(error => disconnected(String(error)));
    cleanup(() => {
      listening = false;
      void watch.then(subscription => subscription?.dispose());
    });
  });

  const available = (tab: SearchTab) => indexed() && active() === tab && !blocked() && !tab.selectedCount();
  const pending = computed(() => {
    const tab = active();
    const update = latest();
    if (!update || !available(tab) || !tab.canRefresh() || applied.get(tab) === update) return;
    if (update.loading || tab.rows()?.indexVersion === update.version) return;
    return tab;
  });

  effect(() => {
    const tab = pending();
    if (!tab) return;
    const delay = Math.max(100, lastRefresh + 300 - performance.now());
    const timer = setTimeout(() => {
      if (pending() !== tab) return;
      const update = latest()!;
      applied.set(tab, update);
      lastRefresh = performance.now();
      void tab.refreshLive(() => {
        if (available(tab)) return true;
        applied.delete(tab);
        return false;
      });
    }, delay);
    cleanup(() => clearTimeout(timer));
  });
  return computed(() => indexed() && !listeningEnabled() && active().rows() != null);
}

