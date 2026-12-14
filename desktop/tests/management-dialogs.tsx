import { host, mount, signal } from "nsh";
import { Window } from "nsh/desktop";
import { Locale } from "cairn-native";
import { Button } from "../components/ui/button";
import { Scrollbar } from "../components/ui/scrollbar";
import { ManagementPanel } from "../src/management-dialog";
import type { Management } from "../src/window-chrome";

const root = "C:\\工作资料\\" + "工程归档\\".repeat(12) + "设计稿";
const empty = host.params.empty === true;
const directories = ["设计稿", "手册", "摄影", "合同", "音效", "字体", "模型", "素材", "剪辑", "报告", "原型", "存档"];
const roots = empty ? [] : host.params.overflow ? directories.map(name => "D:\\工作资料\\" + name) : [root];
const sources = roots.map((root, index) => ({ id: index + 1, kind: "folder", root, state: "synced", count: "12,438", watching: true }));
const record = { source: 1, timestamp: "2026.12.11 18:30", path: root + "\\成品.pdf" };
const entries = empty ? [] : host.params.overflow ? sources.map(source => ({
  ...record, seq: String(sources.length + 1 - source.id), source: source.id, kind: "created", path: source.root + "\\目录.md",
})) : [
  ...(host.params.history ? [
    { ...record, seq: "7", kind: "modified", path: "C:\\周报.md", timestamp: "2026.12.12 08:15" },
    { ...record, seq: "6", kind: "deleted", path: "D:\\月报.md", timestamp: "2026.12.11 20:34" },
  ] : []),
  { ...record, seq: "5", kind: "renamed", oldPath: root + "\\C", path: root + "\\稿" },
  { ...record, seq: "4", kind: "renamed", oldPath: root + "\\缓存.txt", path: root + "\\缓存.txt" },
  { ...record, seq: "3", kind: "renamed", oldPath: root + "\\待整理\\手册.pdf", path: root + "\\归档\\手册.pdf" },
  { ...record, seq: "2", kind: "renamed", oldPath: root + "\\初稿.pdf", timestamp: "2025.09.01 12:45" },
  { ...record, seq: "1", kind: "created", timestamp: "2025.09.01 12:40" },
];
const status = { newest: entries[0]?.seq ?? "0", count: String(entries.length), size: empty ? "0 B" : "256 B", enabled: host.params.off !== true };
const readOnly = () => { throw new Error("Unexpected write in the dialog layout test"); };
const client = {
  sources: async () => {
    if (host.params.fail) throw new Error("无法读取文件夹源");
    return sources;
  },
  journal: async () => ({ status, entries }),
  addFolder: readOnly, removeFolder: readOnly, setJournalEnabled: readOnly,
  rescan: async (id: number) => {
    if (typeof host.params.rescan !== "boolean" || id !== sources[0].id) return readOnly();
    return host.params.rescan;
  },
};

Scrollbar.setTheme();

mount(() => <Window id="main" title="Cairn">{() => {
  const panel = signal<Management | null>(null);
  return <>
    <Button testID="folders" onPress={() => panel.set("folders")}>文件夹源</Button>
    <Button testID="journal" onPress={() => panel.set("journal")}>索引日志</Button>
    <If when={panel()}>{which => <ManagementPanel which={which()} language="zh-CN"
      label={key => Locale.text("zh-CN", key)} client={client} sources={sources}
      updateSources={() => {}} close={() => panel.set(null)} />}</If>
  </>;
}}</Window>);
