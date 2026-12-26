import { expect, open, test } from "nsh/test";
import { hasSelectedResult } from "../selection";

const windowsOptions = { platform: "windows", width: 1280, height: 800, locale: "zh-CN" } as const;
const results = (category: "all" | "bin", filename = "fictional-report.txt") => open("../result-name-hints.tsx", {
  platform: "windows", width: 1280, height: 800, host: { params: { category, filename } },
});

test("tray restore hides and restores the exact vertical position after paging and partial scrolling", async () => {
  const app = await open("../tray-window.tsx", { ...windowsOptions, host: {} });
  const window = app.window("main");
  const anchor = "id:result-row-175";
  await app.waitFor("id:result-row-0");
  await app.keyboard.press("down");
  await app.waitFor("id:selected-count");
  const table = app.layout("id:results-table")!;
  const first = app.layout("id:result-row-0")!;
  const pageSize = Math.floor((table.y + table.height - first.y) / first.height);
  for (let page = 1; page <= 8; page++) {
    await app.keyboard.press("pagedown");
    await app.waitUntil(() => app.layout("id:result-row-" + page * pageSize)?.clipped === false);
  }
  await app.waitFor(anchor);
  async function restoreAt(y: number) {
    await window.pressClose();
    await app.waitUntil(() => window.state()?.visible === false);
    expect(app.windowIds()).toContain("main");
    await app.waitFor(anchor, { state: "gone" });
    await app.host.send("restore");
    await app.waitUntil(() => window.state()?.visible === true);
    await app.waitFor(anchor);
    expect(app.layout(anchor)!.y).toBe(y);
    expect(app.shows("id:selected-count")).toBe(false);
  }
  const paged = app.layout(anchor)!.y;
  await restoreAt(paged);
  await app.scroll("id:results-table", 11);
  await app.waitUntil(() => app.layout(anchor)!.y < paged);
  await restoreAt(app.layout(anchor)!.y);
});

test("a result count change preserves a partially scrolled row on Windows", async () => {
  const app = await open("../result-name-hints.tsx", { ...windowsOptions, host: { params: { many: true } } });
  const anchor = "id:result-row-7";
  await app.waitFor(anchor);
  const start = app.layout(anchor)!.y;
  const distance = 61;
  await app.scroll("id:results-table", distance);
  await app.waitUntil(() => Math.abs(start - app.layout(anchor)!.y - distance) < 1);
  const y = app.layout(anchor)!.y;
  for (const count of [300, 330]) {
    await app.host.send("rowCount", count);
    await app.waitFor("label:Rows " + count);
    expect(app.layout(anchor)!.y).toBe(y);
  }
});

for (const [language, excludeHidden] of [
  ["zh-CN", "排除隐藏文件"],
  ["en-US", "Exclude hidden files"],
] as const) {
  test("the search field exposes its native edit menu in " + language, async () => {
    const app = await open("../../App.tsx", {
      ...windowsOptions, storage: { preferences: JSON.stringify({ language }) },
    });
    await app.waitFor("id:result-row-0");
    expect(app.shows("id:toast-close-hotkey")).toBe(false);
    await app.keyboard.press("x");
    expect(app.value("id:search-input")).toBe("x");
    await app.rightClick("id:search-input");
    expect(app.menu()?.map(item => item.label)).toContain(excludeHidden);
    await app.chooseMenuItem(excludeHidden);
    await app.rightClick("id:search-input");
    expect(app.menu()?.find(item => item.label === excludeHidden)).toMatchObject({ checked: true });
    await app.closeMenu();
    await app.rightClick("id:scope-select");
    await app.waitFor("id:scope-manage");
  });
}

test("the folder toolbar restores text selection on keyboard return", async () => {
  const app = await open("../management-dialogs.tsx", { ...windowsOptions, clock: {} });
  await app.press("id:folders");
  await app.waitFor("id:rescan-1");
  expect(app.enabled("id:folder-add")).toBe(false);
  await app.keyboard.press("Shift+Tab");
  await app.waitFor("text:选择要索引的文件夹");
  await app.keyboard.press("Tab");
  expect(app.value("id:folder-path")).toBe("");
  await app.type("id:folder-path", "C:\\Projects");
  expect(app.enabled("id:folder-add")).toBe(true);
  await app.keyboard.press("Tab");
  await app.keyboard.press("Shift+Tab");
  await app.keyboard.press("Backspace");
  expect(app.value("id:folder-path")).toBe("");
  expect(app.enabled("id:folder-add")).toBe(false);
  await app.keyboard.press("Escape");
  await app.waitFor("id:folder-path", { state: "gone" });
  expect(app.shows("id:folders")).toBe(true);
});

for (const category of ["all", "bin"] as const) test("Delete confirms the selection and Escape cancels in " + category, async () => {
  const app = await results(category);
  await app.press("id:result-row-0");
  await app.keyboard.press("Delete");
  await app.waitFor("id:confirmation");
  expect(app.texts().some(text => text.includes("fictional-report.txt") && text.includes("Delete"))).toBe(true);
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

for (const category of ["all", "bin"] as const) test("a click below the final result clears its selection in " + category, async () => {
  const app = await results(category);
  await app.waitFor(category === "bin" ? "Original location" : "Location");
  const selected = () => hasSelectedResult(app.accessibility("id:results-table")!);
  await app.press("id:result-row-1");
  expect(selected()).toBe(true);
  await app.drag("id:results-table", { x: 0, y: 0 });
  expect(selected()).toBe(false);
});

test("IME composition suspends global shortcuts and commits or cancels the query", async () => {
  const app = await open("./ime-composition.tsx", { platform: "windows", width: 500, height: 300 });
  await app.waitFor("id:ime-input");
  await app.compose("id:ime-input", "Cairn");
  await app.waitFor("text:mode:composing");
  expect(app.shows("text:value:<empty>")).toBe(true);
  await app.keyboard.press("ctrl+t");
  expect(app.shows("text:tabs:0")).toBe(true);
  await app.keyboard.press("Enter");
  await app.waitFor("text:value:Cairn");
  await app.waitFor("text:mode:query");
  await app.keyboard.press("ctrl+t");
  await app.waitFor("text:tabs:1");
  await app.compose("id:ime-input", "husky");
  await app.waitFor("text:mode:composing");
  await app.keyboard.press("Escape");
  await app.waitFor("text:mode:query");
  expect(app.shows("text:value:Cairn")).toBe(true);
  await app.keyboard.press("ctrl+t");
  await app.waitFor("text:tabs:2");
});
