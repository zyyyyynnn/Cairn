import { host, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { Locale, type SearchClient, type SearchRow } from "cairn-native";
import { ResultColumns } from "../src/result-columns";
import { ConfirmationPanel, type Confirmation } from "../components/panel";
import { createToasts, Toaster } from "../components/ui/toast";
import { createTableModes, ResultsTable } from "../src/results-table";
import { SearchTab } from "../src/search-tab";

const snippets = [
  { text: "搜索结果按文件名排序，正文中命中的关键词会加粗显示。", highlights: [{ start: 0, end: 2 }] },
  { text: "按下 F3 可将焦点移回搜索框。", highlights: [{ start: 12, end: 14 }] },
  { text: "切换标签页后，Cairn 会保留每个标签页的搜索条件。", highlights: [{ start: 22, end: 24 }] },
];
const content = host.params.content === true;
const language = content || host.params.degraded || host.params.many ? "zh-CN" : "en-US";
const label = (key: string) => Locale.text(language, key);
const folders = host.params.many ? Array.from({ length: 1001 }, (_, i) => "folder-" + i) : ["draft", "archive"];
const rows: SearchRow[] = host.params.empty ? [] : folders.map(folder => ({
  name: typeof host.params.filename === "string" ? host.params.filename : "fictional-report.txt",
  path: "C:\\fictional\\" + folder, size: "0", modified: "",
  directory: false, icon: "fileText", snippetCount: content && folder === "draft" ? snippets.length : 0, payload: null, binKey: host.params.category === "bin" ? folder : null, created: null, details: null, nameHighlights: [], pathHighlights: [],
}));

function recoveringClient(): SearchClient {
  const notices = host.params.degraded ? [] : ["unreachable", "contentUnreadable"] as const;
  let attempts = 0;
  return {
    async query() {
      const notice = notices[attempts++] ?? null;
      return {
        indexVersion: notice ? null : "1:1", notice, propertyIndexDisabled: host.params.degraded === true && attempts <= 2,
        count: notice ? 0 : rows.length, pageSize: 128, totalSize: null,
        row: index => rows[index], preview: () => [], load: async () => true,
        dispose() {}, [Symbol.dispose]() {},
      };
    },
    async cancel() {}, release() {}, dispose() {}, [Symbol.dispose]() {},
  };
}

mount(() => {
  const toasts = createToasts();
  const modes = createTableModes(() => "fixture");
  const tab = new SearchTab(host.params.recovery || host.params.degraded ? recoveringClient() : undefined);
  const dialog = signal<Confirmation | null>(null);
  const applied = signal(0);
  tab.location.set({ ...tab.location(), category: host.params.category === "bin" ? "bin" : "all",
    text: typeof host.params.query === "string" ? host.params.query : "" });
  function showRows(items: SearchRow[]) {
    const source = { length: items.length, at: (index: number) => ({ index, result: items[index] }) };
    tab.result.set({
      preview: index => index === 0 ? snippets : [], current: () => source, totalSize: null, peek: index => items[index],
      loadedCount: items.length, loadedIndices: limit => items.slice(0, limit).map((_, i) => i),
      loadedRanges: () => items.length ? [{ start: 0, end: items.length }] : [], dispose() {},
    });
  }
  showRows(rows);
  host.on<number>("rowCount", count => showRows(rows.slice(0, count)));
  if (host.params.recovery || host.params.degraded) tab.reload();
  return <Window id="main" title="Cairn">
    <ResultsTable toasts={toasts} tab={tab} modes={modes} layout={new ResultColumns()} viewportWidth={content ? 1280 : 800}
      label={label} language={language}
      confirm={request => dialog.set({ ...request, apply: async () => { applied.update(count => count + 1); } })}
      blocked={dialog() != null} />
    <Toaster queue={toasts} dismissLabel={label("toast_dismiss")} blocked={dialog() != null} />
    <If when={!content}><Text testID="outcome" accessibilityLabel={"Rows " + tab.tableRowCount()}>{tab.error() || "applied=" + applied()}</Text></If>
    <If when={host.params.degraded}><Text role="button" testID="reload" onPress={() => tab.reload()}>{label("status_refresh")}</Text></If>
    <If when={dialog()}>{request => <ConfirmationPanel request={request()} cancel={label("delete_confirm_cancel")} close={() => dialog.set(null)} />}</If>
  </Window>;
});
