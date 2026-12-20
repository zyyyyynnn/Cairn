import { computed, signal, type Signal } from "nsh";
import {
  checkForPackage,
  checkForUpdate,
  downloadPackage,
  restartToPackage,
  type AppUpdate,
  type PackageUpdate,
} from "nsh/updater";
import type { DownloadProgress, UpdateClient, UpdateOutcome, UpdateReport } from "cairn-native";

export type UpdateAction = "check" | "download" | "restart" | "install";
export type UpdateKind = "package" | "app";

export interface Updater {
  checkForPackage(options?: { locale?: string | null }): Promise<PackageUpdate | null>;
  downloadPackage(onProgress?: (progress: { received: number; total?: number | null }) => void): Promise<void>;
  restartToPackage(): Promise<void>;
  checkForUpdate(options?: { locale?: string | null }): Promise<AppUpdate | null>;
  downloadApp(progress: (value: DownloadProgress) => void): Promise<UpdateReport>;
  installApp(): Promise<UpdateReport>;
}

export function nshUpdater(client: Pick<UpdateClient, "downloadApp" | "installApp">): Updater {
  return {
    checkForPackage,
    downloadPackage,
    restartToPackage,
    checkForUpdate,
    downloadApp: progress => client.downloadApp(progress),
    installApp: () => client.installApp(),
  };
}

type Outcome = Exclude<UpdateOutcome, "launched"> | "checkFailed" | "available";

type Status = {
  outcome: Outcome;
  title: string;
  next: UpdateAction | null;
  hint?: string;
  kind?: UpdateKind;
  version?: string;
  size?: string;
  sizeBytes?: number;
};

type Downloading = {
  kind: UpdateKind;
  version: string;
  size?: string;
  sizeBytes?: number;
  progress: Signal<DownloadProgress | null>;
};

type State =
  | { kind: "idle" }
  | { kind: "running"; action: Exclude<UpdateAction, "download"> }
  | { kind: "running"; action: "download"; download: Downloading }
  | { kind: "result"; status: Status };

const titles = {
  current: { title: "update_up_to_date_title", next: "check" },
  checkFailed: { title: "update_check_failed_title", next: "check", hint: "update_check_failed_body" },
  available: { title: "update_available", next: "download" },
  ready: { title: "update_ready" },
  downloadFailed: { title: "update_download_failed_title", next: "download", hint: "update_download_failed_body" },
  verifyFailed: { title: "update_verify_failed_title", next: "download", hint: "update_verify_failed_body" },
  installFailed: { title: "update_install_failed_title", hint: "update_install_failed_body" },
  cancelled: { title: "update_install_cancelled" },
  updated: { title: "update_success_title", next: "check" },
  interrupted: { title: "update_interrupted_title", next: "check", hint: "update_interrupted_body" },
} as const satisfies Record<Outcome, { title: string; next?: UpdateAction; hint?: string }>;

const running = { check: "update_checking", download: "update_downloading", restart: "update_installing", install: "update_installing" } as const;
const commands = { check: "tray_check_updates", download: "menu_download_update", restart: "menu_restart_to_install", install: "menu_restart_to_install" } as const;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return bytes + " B";
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return value.toFixed(1) + " " + units[unit];
}

export function createUpdates(updater: Updater, events: {
  finished: (status: Status) => void; quit: () => void; error: (message: string) => void;
}, options?: { locale?: () => string }) {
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
    return value.kind === "running" && value.action === "download" ? value.download : null;
  });
  const target = computed(() => {
    const active = download();
    if (active) return { kind: active.kind, version: active.version, size: active.size };
    const status = result();
    return status?.version ? { kind: status.kind, version: status.version, size: status.size } : null;
  });
  const transferred = () => {
    const active = download();
    const received = active?.progress()?.received;
    if (!received) return "";
    const total = active?.size || active?.progress()?.total;
    return total ? received + " / " + total : received;
  };

  function statusOf(outcome: Outcome, extra?: Partial<Status>): Status {
    const base: { title: string; next?: UpdateAction; hint?: string } = titles[outcome];
    return { outcome, title: base.title, hint: base.hint, ...extra, next: extra?.next ?? base.next ?? null };
  }
  function appStatus(version?: string, size?: string) {
    return { kind: "app" as const, version, size };
  }
  function finish(status: Status) {
    state.set({ kind: "result", status });
    events.finished(status);
  }
  function fail(error: unknown) {
    events.error(String(error));
  }

  async function runCheck(manual: boolean) {
    if (busy() || state().kind === "running") return;
    if (!manual && result()) return;
    state.set({ kind: "running", action: "check" });
    const locale = options?.locale?.() || undefined;
    try {
      const pkg = await updater.checkForPackage({ locale });
      if (pkg) {
        finish(statusOf("available", {
          kind: "package", version: pkg.version,
          size: pkg.size ? formatBytes(pkg.size) : undefined,
          sizeBytes: pkg.size ?? undefined,
        }));
        return;
      }
      const app = await updater.checkForUpdate({ locale });
      if (app) {
        finish(statusOf("available", appStatus(app.version)));
        return;
      }
      if (manual) finish(statusOf("current"));
      else state.set({ kind: "idle" });
    } catch (error) {
      if (manual) finish(statusOf("checkFailed"));
      else {
        state.set({ kind: "idle" });
        console.warn("update check failed:", error);
      }
    }
  }

  async function runDownload() {
    const before = result();
    if (!before?.version || !before.kind) return;
    const active: Downloading = {
      kind: before.kind, version: before.version, size: before.size,
      sizeBytes: before.sizeBytes,
      progress: signal<DownloadProgress | null>(null),
    };
    state.set({ kind: "running", action: "download", download: active });
    try {
      if (active.kind === "package") {
        await updater.downloadPackage(({ received, total }) => {
          const totalBytes = total ?? active.sizeBytes;
          active.progress.set({
            received: formatBytes(received),
            total: totalBytes ? formatBytes(totalBytes) : null,
            fraction: totalBytes ? Math.min(received / totalBytes, 1) : null,
          });
        });
        finish(statusOf("ready", {
          kind: "package", version: before.version, size: before.size, sizeBytes: before.sizeBytes, next: "restart",
        }));
        return;
      }
      const report = await updater.downloadApp(progress => active.progress.set(progress));
      if (report.outcome === "ready") {
        finish(statusOf("ready", {
          ...appStatus(report.version ?? before.version, report.size ?? before.size),
          next: "install",
        }));
      } else if (report.outcome === "current") {
        finish(statusOf("current"));
      } else if (report.outcome === "verifyFailed") {
        finish(statusOf("verifyFailed", appStatus(before.version, before.size)));
      } else {
        finish(statusOf("downloadFailed", appStatus(before.version, before.size)));
      }
    } catch (error) {
      const message = String(error);
      if (active.kind === "package" && message.includes("refused")) {
        finish(statusOf("verifyFailed", {
          kind: "package", version: before.version, size: before.size, sizeBytes: before.sizeBytes,
        }));
      } else if (active.kind === "package") {
        finish(statusOf("downloadFailed", {
          kind: "package", version: before.version, size: before.size, sizeBytes: before.sizeBytes,
        }));
      } else {
        fail(error);
        state.set({ kind: "result", status: before });
      }
    }
  }

  async function runRestart() {
    const before = result();
    state.set({ kind: "running", action: "restart" });
    try {
      await updater.restartToPackage();
      events.quit();
    } catch {
      finish(statusOf("installFailed", {
        kind: "package", version: before?.version, size: before?.size, sizeBytes: before?.sizeBytes, next: "restart",
      }));
    }
  }

  async function runInstall() {
    const before = result();
    state.set({ kind: "running", action: "install" });
    try {
      const report = await updater.installApp();
      if (report.outcome === "launched") { events.quit(); return; }
      const app = appStatus(before?.version, before?.size);
      if (report.outcome === "cancelled") {
        finish(statusOf("cancelled", { ...app, next: "install" }));
      } else if (report.outcome === "verifyFailed") {
        finish(statusOf("verifyFailed", app));
      } else {
        finish(statusOf("installFailed", { ...app, next: "download" }));
      }
    } catch (error) {
      fail(error);
      state.set(before ? { kind: "result", status: before } : { kind: "idle" });
    }
  }

  async function perform(action: UpdateAction) {
    if (next() !== action) return;
    if (action === "check") await runCheck(true);
    else if (action === "download") await runDownload();
    else if (action === "restart") await runRestart();
    else await runInstall();
  }

  function startup(report: UpdateReport | null) {
    if (report && state().kind === "idle") {
      finish(statusOf(report.outcome === "updated" ? "updated" : "interrupted", {
        version: report.version ?? undefined, size: report.size ?? undefined,
      }));
    }
  }

  return {
    startup,
    checkSilently: () => runCheck(false),
    perform, busy, next, title, download, target, transferred, result,
    trayLabel: computed(() => {
      const action = next();
      return action === "check" ? commands.check : action === "download" ? "update_view" : action ? "update_ready" : "update_view";
    }),
    buttonLabel: (action: UpdateAction) => result()?.hint && action === "check" ? "update_retry" : commands[action],
  };
}

export type Updates = ReturnType<typeof createUpdates>;
