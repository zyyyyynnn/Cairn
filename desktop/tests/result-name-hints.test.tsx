import { expect, open, test } from "nsh/test";
import { hasSelectedResult } from "./selection";

const results = (category: "all" | "bin", filename = "fictional-report.txt") => open("./result-name-hints.tsx", {
  platform: "windows", width: 1280, height: 800, host: { params: { category, filename } },
});

test("scrolling results dismisses visible and pending path hints until a new hover", async () => {
  const app = await open("./result-name-hints.tsx", {
    platform: "windows", width: 1280, height: 800, host: { params: { many: true } }, clock: {},
  });
  const path = (row: number) => "C:\\fictional\\folder-" + row;
  const y = () => app.layout("id:result-name-7")!.y;
  await app.waitFor(path(7));
  const start = y();
  await app.hover(path(7));
  await app.waitUntil(() => app.count(path(7)) === 2);
  await app.scroll("id:results-table", 28);
  expect(y()).toBe(start - 28);
  expect(app.count(path(7))).toBe(1);
  await app.clock!.runFor(650);
  expect(app.count(path(7))).toBe(1);
  await app.hover(path(8));
  await app.waitUntil(() => app.count(path(8)) === 2);
  await app.scroll("id:results-table", 8);
  expect(y()).toBe(start - 36);
  expect(app.count(path(8))).toBe(1);
  await app.scroll("id:results-table", -8);
  await app.hover("id:column-name");
  await app.clock!.runFor(650);
  await app.hover(path(9));
  await app.clock!.runFor(100);
  await app.scroll("id:results-table", -28);
  await app.clock!.runFor(650);
  expect(y()).toBe(start);
  expect(app.count(path(9))).toBe(1);
});

test("F2 selects the stem and a rejected name stays editable", async () => {
  const app = await results("all", "𐐀.归档.txt");
  await app.press("id:result-row-0");
  await app.keyboard.press("F2");
  await app.waitFor("id:rename-result");
  await app.type("id:rename-result", "CON");
  expect(app.value("id:rename-result")).toBe("CON.txt");
  await app.keyboard.press("Enter");
  await app.waitFor("Windows reserves this name. Choose a different name.");
  expect(app.shows("id:toast-rename-1")).toBe(true);
  expect(app.accessibility("id:toast-rename-1")?.role).toBe("alert");
  expect(app.shows("id:toast-action-rename-1")).toBe(false);
  expect(app.enabled("id:rename-result")).toBe(true);
  expect(app.value("id:rename-result")).toBe("CON.txt");
  await app.keyboard.press("Escape");
  await app.waitFor("id:rename-result", { state: "gone" });
  await app.waitFor("id:toast-rename-1", { state: "gone" });
});

test("toast limits keep one notice per operation and leave results available", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800,
    host: { params: { many: true } } });
  await app.press("id:result-row-0");
  await app.keyboard.press("ctrl+a");
  await app.waitFor("已达到选择上限");
  await app.keyboard.press("ctrl+a");
  expect(app.count("id:toast-selection-limit")).toBe(1);
  expect(app.accessibility("id:toast-selection-limit")?.role).toBe("status");
  await app.keyboard.press("ctrl+enter");
  await app.waitFor("未打开文件夹");
  expect(app.shows("id:toast-selection-limit")).toBe(true);
  expect(app.shows("id:result-row-0")).toBe(true);
  expect(app.shows("applied=0")).toBe(true);
});

test("toast for a degraded query keeps the listing and clears on recovery", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800,
    host: { params: { degraded: true } } });
  await app.waitFor("开启属性索引后才能按属性搜索");
  expect(app.shows("id:result-row-0")).toBe(true);
  await app.press("id:reload");
  await app.waitFor("id:results-reveal", { state: "gone" });
  expect(app.count("id:toast-property-index")).toBe(1);
  await app.press("id:reload");
  await app.waitFor("id:toast-property-index", { state: "gone" });
  expect(app.shows("id:result-row-0")).toBe(true);
});

for (const category of ["all", "bin"] as const) test("Delete confirms the selection and Escape cancels in " + category, async () => {
  const app = await results(category);
  await app.press("id:result-row-0");
  await app.keyboard.press("Delete");
  await app.waitFor("id:confirmation");
  expect(app.texts().some(text => text.includes("fictional-report.txt") && text.includes("Delete"))).toBe(true);
  expect(app.texts().includes("Delete")).toBe(true);
  if (category === "bin") expect(app.texts().includes("You can't restore this item after deletion.")).toBe(true);
  await app.keyboard.press("Escape");
  await app.waitFor("id:confirmation", { state: "gone" });
  await app.waitFor("applied=0");
  await app.keyboard.press("ctrl+a");
  await app.keyboard.press("Delete");
  await app.waitFor("id:confirmation");
  const title = app.texts().find(text => text.startsWith("Delete "))?.replace(/[\u2068\u2069]/g, "");
  expect(title).toBe(category === "bin" ? "Delete 2 items permanently?" : "Delete 2 items?");
  await app.keyboard.press("Enter");
  await app.waitFor("applied=1");
  await app.waitFor("id:confirmation", { state: "gone" });
});

test("Tab moves the default action to Cancel without moving either button", async () => {
  const app = await results("bin");
  await app.press("id:result-row-0");
  await app.keyboard.press("Delete");
  await app.waitFor("id:confirmation");
  const buttons = () => ["id:confirm-action", "id:confirm-cancel"].map(id => app.layout(id));
  const before = buttons();
  await app.keyboard.press("Tab");
  expect(buttons()).toEqual(before);
  await app.keyboard.press("Enter");
  await app.waitFor("id:confirmation", { state: "gone" });
  await app.waitFor("applied=0");
});

test("whole bin commands ask about all items and allow cancellation", async () => {
  const app = await results("bin");
  for (const [action, description, confirm] of [
    ["Restore all items", "All items will return to their original locations.", "Restore all"],
    ["Empty Recycle Bin", "This permanently deletes everything in the Recycle Bin. You can't undo this.", "Empty bin"],
  ]) {
    await app.rightClick("id:result-row-0");
    await app.press("role:menuitem[" + action + "]");
    await app.waitFor(description);
    expect(app.texts().includes(confirm)).toBe(true);
    await app.press("id:confirm-cancel");
    await app.waitFor("id:confirmation", { state: "gone" });
    await app.waitFor("applied=0");
  }
});

test("row context menu shows the shortcut beside each bound command", async () => {
  const app = await results("all");
  await app.rightClick("id:result-row-0");
  await app.waitFor("text:F2");
  for (const label of ["Enter", "Del", "Ctrl+Enter", "Alt+Enter", "Ctrl+C", "Ctrl+Shift+N"]) {
    expect(app.shows("text:" + label)).toBe(true);
  }
});

test("renaming one result keeps the name hint on a namesake in another folder", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 800, height: 600, clock: {} });
  await app.rightClick("id:result-row-0");
  await app.press("role:menuitem[Rename]");
  await app.waitFor("id:rename-result");
  const name = "text:fictional-report.txt";
  const before = app.count(name);
  await app.hover("id:rename-result");
  await app.clock!.runFor(700);
  expect(app.count(name)).toBe(before);
  await app.hover("id:result-row-1");
  await app.clock!.runFor(700);
  expect(app.count(name)).toBe(before + 1);
  await app.keyboard.press("Escape");
  await app.waitFor("id:rename-result", { state: "gone" });
});

test("content preview follows hover, pin, Escape and the selected row", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800, clock: {},
    host: { params: { content: true, filename: "Windows 文件搜索使用指南与常见问题解答（中文修订版）.txt" } } });
  await app.waitFor("id:content-match-0");
  expect(app.layout("id:content-match-1")).toBeNull();
  const outside = "text:C:\\fictional\\archive";
  const name = app.layout("id:result-name-0")!;
  expect(name.x + name.width).toBeLessThan(app.layout("id:content-match-0")!.x);
  await app.hover("id:content-match-0");
  await app.clock!.runFor(220);
  await app.waitFor("id:content-preview");
  await app.hover("id:content-preview");
  await app.clock!.runFor(400);
  expect(app.layout("id:content-preview")).not.toBeNull();
  await app.hover(outside);
  await app.clock!.runFor(400);
  await app.waitFor("id:content-preview", { state: "gone" });
  await app.press("id:content-match-0");
  await app.hover(outside);
  await app.clock!.runFor(400);
  await app.waitFor("id:content-preview");
  await app.keyboard.press("Escape");
  await app.waitFor("id:content-preview", { state: "gone" });
  await app.press("id:result-row-0");
  await app.keyboard.press("alt+space");
  await app.waitFor("id:content-preview");
  await app.press(outside);
  await app.waitFor("id:content-preview", { state: "gone" });
});

for (const [category, query, message] of [
  ["all", "", "The index is empty. Check whether the scan has finished"],
  ["bin", "   ", "The Recycle Bin is empty"],
  ["bin", "report", "No matches. Clear the search to see all items"],
]) test("empty results distinguish " + message, async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800,
    host: { params: { empty: true, category, query } } });
  await app.waitFor(message);
  expect(app.accessibility("id:empty-results")!.name).toBe(message);
  expect(app.layout("id:result-row-0")).toBeNull();
});

test("result notice replaces stale rows and recovers through the inline action", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800, clock: {},
    host: { params: { recovery: true, content: true } } });
  await app.waitFor("无法连接后台服务");
  expect(app.layout("id:result-row-0")).toBeNull();
  const body = app.layout("id:empty-results")!;
  const art = app.layout("id:empty-illustration")!;
  const checkLayout = () => {
    const message = app.layout("id:empty-message")!;
    const action = app.layout("id:result-retry")!;
    expect(Math.abs((art.y + action.y + action.height) / 2 - body.y - body.height / 2)).toBeLessThan(1);
    expect(Math.abs((message.x + action.x + action.width) / 2 - body.x - body.width / 2)).toBeLessThan(1);
    expect(action.x).toBeGreaterThan(message.x + message.width);
    expect(Math.abs(message.y + message.height / 2 - action.y - action.height / 2)).toBeLessThan(1);
  };
  checkLayout();
  expect(app.accessibility("id:result-retry")!.name).toBe("重新连接");
  await app.hover("id:result-retry");
  await app.clock!.runFor(600);
  await app.waitFor("text:重新连接");
  await app.press("id:result-retry");
  await app.waitFor("无法读取内容搜索状态");
  checkLayout();
  expect(app.accessibility("id:result-retry")!.name).toBe("刷新");
  await app.press("id:result-retry");
  await app.waitFor("id:result-row-0");
  expect(app.layout("id:empty-results")).toBeNull();
});

for (const category of ["all", "bin"] as const) test("a click below the final result clears its selection in " + category, async () => {
  const app = await results(category);
  await app.waitFor(category === "bin" ? "Original location" : "Location");
  const selected = () => hasSelectedResult(app.accessibility("id:results-table")!);
  await app.press("id:result-row-1");
  expect(selected()).toBe(true);
  await app.drag("id:results-table", { x: 0, y: 0 });
  expect(selected()).toBe(false);
});
