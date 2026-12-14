import { computed, signal, type Signal } from "nsh";
import type { DownloadProgress, UpdateAction, UpdateClient, UpdateOutcome, UpdateReport } from "cairn-native";

const outcomes = {
  current:        { title: "update_up_to_date_title", next: "check" },
  noReleases:     { title: "update_no_releases_body", next: "check" },
  checkFailed:    { title: "update_check_failed_title", next: "check", hint: "update_check_failed_body" },
  incomplete:     { title: "update_incomplete_title", next: "check", hint: "update_incomplete_body" },
  available:      { title: "update_available", next: "download" },
  downloadFailed: { title: "update_download_failed_title", next: "download", hint: "update_download_failed_body" },
  verifyFailed:   { title: "update_verify_failed_title", next: "download", hint: "update_verify_failed_body" },
  installFailed:  { title: "update_install_failed_title", next: "download", hint: "update_install_failed_body" },
  ready:          { title: "update_ready", next: "install" },
  cancelled:      { title: "update_cancelled_title", next: "install" },
  updated:        { title: "update_success_title", next: "check" },
  interrupted:    { title: "update_interrupted_title", next: "check", hint: "update_interrupted_body" },
} as const satisfies Record<Exclude<UpdateOutcome, "launched">, { title: string; next: UpdateAction; hint?: string }>;

const running = { check: "update_checking", download: "update_downloading", install: "update_installing" } as const;
const commands = { check: "tray_check_updates", download: "menu_download_update", install: "menu_restart_to_install" } as const;

type Status = UpdateReport & { title: string; next: UpdateAction; hint?: string };
type State =
  | { kind: "idle" }
  | { kind: "running"; action: "check" | "install" }
  | { kind: "running"; action: "download"; release: Pick<UpdateReport, "version" | "size">; progress: Signal<DownloadProgress | null> }
  | { kind: "result"; status: Status };

export function createUpdates(client: Pick<UpdateClient, "perform">, events: {
  finished: (status: Status) => void; quit: () => void; error: (message: string) => void;
}) {
  const state = signal<State>({ kind: "idle" });
  const result = computed(() => {
    const value = state();
    return value.kind === "result" ? value.status : null;
  });
  const busy = computed(() => {
    const value = state();
    return value.kind === "running" ? value.action : null;
  });
  const next = computed(() => busy() ? null : result()?.next ?? "check");
  const title = computed(() => {
    const action = busy();
    return action ? running[action] : result()?.title ?? "";
  });
  const download = computed(() => {
    const value = state();
    return value.kind === "running" && value.action === "download" ? value : null;
  });
  const transferred = () => {
    const active = download();
    const received = active?.progress()?.received;
    if (!received) return "";
    return active?.release.size ? received + " / " + active.release.size : received;
  };
  function finish(report: UpdateReport) {
    if (report.outcome === "launched") { events.quit(); return; }
    const status = { ...outcomes[report.outcome], ...report };
    state.set({ kind: "result", status });
    events.finished(status);
  }
  async function perform(action: UpdateAction) {
    if (next() !== action) return;
    const before = state();
    let operation: State;
    if (action === "download") {
      if (before.kind !== "result") return;
      operation = { kind: "running", action, release: before.status, progress: signal<DownloadProgress | null>(null) };
    } else {
      operation = { kind: "running", action };
    }
    state.set(operation);
    let report: UpdateReport;
    try {
      report = await client.perform(action, progress => {
        if (operation.action === "download") operation.progress.set(progress);
      });
    } catch (error) {
      state.set(before);
      events.error(String(error));
      return;
    }
    finish(report);
  }
  function startup(report: UpdateReport | null) {
    if (report && state().kind === "idle") finish(report);
  }
  return {
    startup, perform, busy, next, title, download, transferred, result,
    trayLabel: computed(() => next() === "check" ? commands.check : next() === "install" ? "update_ready" : "update_view"),
    buttonLabel: (action: UpdateAction) => result()?.hint && action === "check" ? "update_retry" : commands[action],
  };
}

export type Updates = ReturnType<typeof createUpdates>;
