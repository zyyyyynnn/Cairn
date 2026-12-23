import type { Confirmation } from "../components/panel";
import type { ToastSink } from "../components/ui/toast";
import type { MenuItem } from "nsh/desktop";
import { Locale, Shell, type SearchRow } from "cairn-native";
import type { ResultTargets, SearchTab } from "./search-tab";
import type { Label } from "./window-chrome";

export const resultPath = (row: SearchRow) => row.path + (/[\\/]$/.test(row.path) ? "" : "\\") + row.name;

const MAX_REVEAL_TARGETS = 8;

/** The first selected row in each parent folder (case-insensitive), in selection order. */
export function revealTargets(rows: SearchRow[]): SearchRow[] {
  const seen = new Set<string>();
  const targets: SearchRow[] = [];
  for (const row of rows) {
    const path = resultPath(row);
    const parent = path.slice(0, Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"))).toLowerCase();
    if (!seen.has(parent)) { seen.add(parent); targets.push(row); }
  }
  return targets;
}

export type ResultActions = {
  toasts: ToastSink;
  rename: (row: SearchRow) => void;
  confirm: (request: Confirmation) => void;
  language: string;
  blocked: () => boolean;
  revealLimit: (count: number, limit: number) => string;
};

export function fileActionFailed(toasts: ToastSink, label: Label, error: unknown) {
  toasts.show({ id: "file-action", kind: "error", title: label("file_action_failed_title"),
    description: error instanceof Error ? error.message : String(error) });
}

export function resultCommands(targets: ResultTargets, tab: SearchTab, label: Label, actions: ResultActions) {
  const { target: row, rows, renameTarget } = targets;
  const path = resultPath(row);
  const bin = row.binKey != null;
  const identities = () => rows.flatMap(item => item.binKey != null ? [item.binKey] : []);
  const binOperation = async (action: "restore" | "delete" | "empty" | "restoreAll") => {
    const id = "bin-" + action;
    const title = label(action === "delete" ? "recycle_bin_delete_failed" :
      action === "empty" ? "recycle_bin_empty_failed" : "recycle_bin_restore_failed");
    const report = (description: string) => actions.toasts.show({ id, kind: "error", title, description });
    try {
      const outcome = action === "restore" || action === "delete"
        ? await tab.binAction(actions.language, action, identities())
        : await tab.binAction(actions.language, action);
      if (outcome?.failure) report(outcome.failure);
      else if (outcome) actions.toasts.dismiss(id);
    } catch (error) {
      if (action !== "restore") throw error;
      report(error instanceof Error ? error.message : String(error));
    }
  };
  const copy = (value: (item: SearchRow) => string) => Shell.copyText(rows.map(value).join("\r\n"));
  const remove = () => {
    const many = rows.length > 1;
    const description = bin
      ? (many ? "recycle_bin_delete_confirm_description_many" : "recycle_bin_delete_confirm_description")
      : (many ? "delete_confirm_description_many" : "delete_confirm_description");
    actions.confirm({
      title: Locale.deleteTitle(actions.language, bin, rows[0].name, rows.length),
      description: label(description),
      action: label(bin ? "recycle_bin_delete_confirm_action" : "delete_confirm_action"), destructive: true,
      apply: async () => {
        if (bin) await binOperation("delete");
        else {
          try { await Shell.trash(rows.map(resultPath), actions.language); }
          finally { tab.reload(); }
        }
      },
    });
  };
  const all = (operation: "restoreAll" | "empty") => {
    const empty = operation === "empty";
    actions.confirm({
      title: label(empty ? "recycle_bin_empty_confirm_title" : "recycle_bin_restore_all_confirm_title"),
      description: label(empty ? "recycle_bin_empty_confirm_description" : "recycle_bin_restore_all_confirm_description"),
      action: label(empty ? "recycle_bin_empty_confirm_action" : "recycle_bin_restore_all_confirm_action"),
      destructive: empty,
      apply: () => binOperation(operation),
    });
  };
  const reveal = async () => {
    const folders = revealTargets(rows);
    if (folders.length > MAX_REVEAL_TARGETS) {
      actions.toasts.show({ id: "reveal-limit", kind: "warning", title: label("reveal_limit_title"),
        description: actions.revealLimit(folders.length, MAX_REVEAL_TARGETS) });
      return;
    }
    actions.toasts.dismiss("reveal-limit");
    for (const folder of folders) await Shell.reveal(resultPath(folder));
  };
  const searchHere = () => {
    const query = tab.location().text.replace(/(^|\s)parent:(?:"[^"]*(?:"|$)|[^\s]*)/i, " ").trim();
    tab.navigate({ text: ['parent:"' + (row.directory ? path : row.path) + '"', query].filter(Boolean).join(" ") });
  };
  function command(run?: () => unknown) {
    if (!run) return undefined;
    return () => {
      if (actions.blocked()) return;
      void Promise.resolve().then(run).catch(error => fileActionFailed(actions.toasts, label, error));
    };
  }
  return {
    open: command(row.payload === "" ? undefined : () => openResult(row, actions.language)),
    rename: command(!bin && renameTarget ? () => actions.rename(renameTarget) : undefined),
    reveal: command(bin ? undefined : reveal),
    searchHere: command(bin ? undefined : searchHere),
    properties: command(bin ? undefined : () => Shell.properties(path)),
    copyPath: command(() => copy(bin ? item => item.path : resultPath)),
    copyName: command(() => copy(item => item.name)),
    remove: command(remove),
    restore: command(bin ? () => binOperation("restore") : undefined),
    restoreAll: command(bin ? () => all("restoreAll") : undefined),
    empty: command(bin ? () => all("empty") : undefined),
  };
}

export type ResultCommand = keyof ReturnType<typeof resultCommands>;

export type ResultCommandBinding = {
  readonly keys: readonly string[];
  readonly hint?: string;
};

/** Key bindings and context-menu hints per result command; activation-only hints are not bound globally. */
export const resultCommandBindings: Record<ResultCommand, ResultCommandBinding> = {
  open: { keys: [], hint: "enter" },
  rename: { keys: ["f2"] },
  reveal: { keys: ["ctrl+enter"] },
  searchHere: { keys: [] },
  properties: { keys: ["alt+enter"] },
  copyPath: { keys: ["ctrl+c", "ctrl+insert", "ctrl+shift+c"] },
  copyName: { keys: ["ctrl+shift+n"] },
  remove: { keys: ["delete"] },
  restore: { keys: [] },
  restoreAll: { keys: [] },
  empty: { keys: [] },
};

export function openResult(row: SearchRow, language: string): Promise<void> | undefined {
  if (row.payload === "") return undefined;
  return Shell.open(row.payload ?? resultPath(row), language);
}

export function resultMenu(targets: ResultTargets, tab: SearchTab, label: Label, actions: ResultActions): MenuItem[] {
  const commands = resultCommands(targets, tab, label, actions);
  const bin = targets.target.binKey != null;
  const item = (key: string, command: ResultCommand, onSelect?: () => void): MenuItem => {
    const binding = resultCommandBindings[command];
    const shortcut = binding.hint ?? binding.keys[0];
    return { label: label(key), disabled: !onSelect, onSelect, destructive: command === "remove" || command === "empty",
      ...(shortcut !== undefined ? { shortcut } : {}) };
  };
  const items = [item("ctx_open", "open", commands.open)];
  if (bin) {
    items.push(item("ctx_restore", "restore", commands.restore), item("ctx_restore_all", "restoreAll", commands.restoreAll));
  } else {
    items.push(item("ctx_rename", "rename", commands.rename), item("ctx_open_path", "reveal", commands.reveal),
      item("ctx_search_in_dir", "searchHere", commands.searchHere));
  }
  items.push(item(bin ? "ctx_copy_original_location" : "ctx_copy_path", "copyPath", commands.copyPath),
    item("ctx_copy_name", "copyName", commands.copyName), { type: "separator" },
    item(bin ? "ctx_delete_permanently" : "ctx_delete", "remove", commands.remove), { type: "separator" },
    bin ? item("ctx_empty_recycle_bin", "empty", commands.empty) : item("ctx_properties", "properties", commands.properties));
  return items;
}
