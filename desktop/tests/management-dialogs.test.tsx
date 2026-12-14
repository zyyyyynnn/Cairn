import { expect, open, test } from "nsh/test";

test("a folder rescan acknowledges only accepted requests and rejects in place", async () => {
  for (const rescan of [true, false]) {
    const app = await open("./management-dialogs.tsx", {
      platform: "windows", width: 1280, height: 800, host: { params: { rescan } },
    });
    await app.press("id:folders");
    await app.waitFor("id:rescan-1");
    await app.press("id:rescan-1");
    await app.waitFor(rescan ? "已启动索引扫描" : "无法启动索引扫描");
    expect(app.shows("id:toast-rescan-1")).toBe(rescan);
    expect(app.shows("id:folders-status")).toBe(!rescan);
    expect(app.shows("id:folder-source-1")).toBe(true);
  }
});

test("the folder toolbar keeps its actions aligned and restores text selection on keyboard return", async () => {
  const app = await open("./management-dialogs.tsx", { platform: "windows", width: 1280, height: 800, clock: {} });
  await app.press("id:folders");
  await app.waitFor("id:rescan-1");
  const path = app.layout("id:folder-path")!;
  const picker = app.layout("id:folder-picker")!;
  const add = app.layout("id:folder-add")!;
  const remove = app.layout("id:remove-1")!;
  expect(path.x).toBe(app.layout("id:folder-source-1")!.x + 32);
  expect(picker.x + picker.width).toBeLessThan(path.x);
  expect(add.x + add.width / 2).toBe(remove.x + remove.width / 2);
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
});

test("long folder sources keep two lines and a rename shares the journal row grid", async () => {
  const app = await open("./management-dialogs.tsx", { platform: "windows", width: 1280, height: 800, clock: {} });
  await app.press("id:folders");
  await app.waitFor("id:folder-source-1");
  expect(app.layout("id:folder-source-1")!.height).toBe(40);
  const root = "C:\\工作资料\\" + "工程归档\\".repeat(12) + "设计稿";
  expect(app.layout(root)!.x).toBe(app.layout("id:folder-path")!.x);
  await app.type("id:folder-path", "C:");
  await app.keyboard.press("Escape");
  await app.waitFor("id:folder-path", { state: "gone" });
  await app.press("id:journal");
  await app.waitFor("text:初稿.pdf");
  const renamed = app.layout("id:journal-entry-2")!;
  const created = app.layout("id:journal-entry-1")!;
  expect(renamed.height).toBe(32);
  expect(created.height).toBe(32);
  expect(created.y).toBe(renamed.y + renamed.height);
  const before = app.layout("text:初稿.pdf")!;
  const arrow = app.layout("text:→ >> nth=2")!;
  const after = app.layout("text:成品.pdf")!;
  expect(before.y).toBe(after.y);
  expect(arrow.y).toBe(before.y);
  expect(before.x + before.width).toBeLessThan(arrow.x);
  expect(arrow.x + arrow.width).toBeLessThan(after.x);
  const search = app.layout("id:journal-filter-icon")!;
  const record = app.layout("id:journal-record")!;
  const label = app.layout("id:journal-record-label")!;
  const center = search.x + search.width / 2;
  const latin = app.layout("text:C >> nth=0")!;
  const firstArrow = app.layout("text:→ >> nth=0")!;
  const firstTarget = app.layout("text:稿 >> nth=0")!;
  expect(Math.abs(center - (record.x + label.x) / 2)).toBeLessThan(1);
  const filter = app.layout("id:journal-filter")!;
  expect(filter.x).toBe(renamed.x + 32);
  expect(latin.x).toBe(filter.x);
  expect(latin.x + latin.width).toBeLessThan(firstArrow.x);
  expect(firstArrow.x + firstArrow.width).toBeLessThan(firstTarget.x);
  expect(before.x).toBe(latin.x);
  const moved = app.layout("text:待整理\\手册.pdf")!;
  expect(moved.x).toBe(before.x);
  expect(moved.y).toBe(before.y - renamed.height);
  expect(app.layout("text:归档\\手册.pdf")!.y).toBe(moved.y);
  expect(app.layout(root + "\\缓存.txt")!.x).toBe(latin.x);
  expect(app.layout(root + "\\成品.pdf")!.x).toBe(latin.x);
  expect(label.x).toBe(filter.x);
  expect(app.accessibility("id:journal-record")).toMatchObject({ role: "checkbox", name: "记录索引变更", checked: "true" });
  expect(before.height).toBeGreaterThanOrEqual(16);
  expect(before.y + before.height).toBeLessThanOrEqual(created.y);
  await app.hover("text:初稿.pdf");
  await app.clock!.runFor(650);
  await app.waitFor(root + "\\初稿.pdf");
  expect(app.shows("→ " + root + "\\成品.pdf")).toBe(true);
  await app.hover("id:journal-filter");
  await app.type("id:journal-filter", "初稿");
  await app.waitFor("id:journal-entry-1", { state: "gone" });
  expect(app.shows("id:journal-entry-3")).toBe(false);
  expect(app.shows("text:成品.pdf")).toBe(true);
  expect(app.layout("id:journal-filter")!.y).toBe(filter.y);
  expect(app.layout("id:journal-list")!.height).toBe(32);
  await app.type("id:journal-filter", "不存在");
  await app.waitFor("id:journal-empty");
  expect(app.layout("id:journal-filter")!.y).toBe(filter.y);
  expect(app.layout("id:journal-empty")!.x).toBe(filter.x);
});

test("journal dates retain full details and changing filter kind keeps the toolbar in place", async () => {
  const app = await open("./management-dialogs.tsx", {
    platform: "windows", width: 1280, height: 800, clock: { time: new Date(2026, 11, 12, 19) },
    host: { params: { history: true } },
  });
  await app.press("id:journal");
  await app.waitFor("id:journal-entry-7");
  const filter = app.layout("id:journal-filter")!;
  expect(app.layout("id:journal-list")).toMatchObject({ width: 560, height: 192 });
  expect(app.shows("text:08:15")).toBe(true);
  expect(app.shows("text:12.11 20:34")).toBe(true);
  expect(app.shows("text:2025.09.01")).toBe(true);
  expect(app.accessibility("id:journal-time-2")?.name).toBe("2025.09.01 12:45");
  expect(app.value("id:journal-filter")).toBe("");
  await app.keyboard.press("Tab");
  expect(app.value("id:journal-filter")).toBe("");
  await app.keyboard.press("Shift+Tab");
  expect(app.value("id:journal-filter")).toBe("");
  for (let i = 0; i < 3; i++) await app.keyboard.press("Tab");
  await app.waitFor("text:2026.12.12 08:15");
  await app.hover("id:journal-time-6");
  await app.waitFor("text:2026.12.11 20:34");
  expect(app.shows("text:2026.12.12 08:15")).toBe(false);
  const timeY = app.layout("id:journal-time-6")!.y;
  await app.scroll("id:journal-list", 32);
  expect(app.layout("id:journal-time-6")!.y).toBe(timeY - 32);
  expect(app.shows("text:2026.12.11 20:34")).toBe(false);
  await app.hover("id:journal-time-2");
  await app.waitFor("text:2025.09.01 12:45");
  await app.scroll("id:journal-list", -32);
  expect(app.shows("text:2025.09.01 12:45")).toBe(false);
  expect(app.accessibility("id:journal-kind-trigger")?.name).toBe("类型 · 全部");
  await app.press("id:journal-kind-trigger");
  await app.press("id:journal-kind-deleted");
  await app.waitFor("id:journal-kind-deleted", { state: "gone" });
  expect(app.accessibility("id:journal-kind-trigger")?.name).toBe("类型 · 删除");
  expect(app.layout("id:journal-filter")!.y).toBe(filter.y);
  expect(app.layout("id:journal-list")!.height).toBe(32);
  expect(app.shows("id:journal-entry-6")).toBe(true);
});

test("scrollbars follow the two list viewports and leave when a journal filter fits", async () => {
  const app = await open("./management-dialogs.tsx", {
    platform: "windows", width: 1280, height: 800, host: { params: { overflow: true } },
  });
  for (const [panel, list, last] of [
    ["folders", "folder-list", "folder-source-12"],
    ["journal", "journal-list", "journal-entry-1"],
  ]) {
    await app.press("id:" + panel);
    await app.waitFor("label:Scrollbar");
    const viewport = app.layout("id:" + list)!;
    expect(app.layout("label:Scrollbar")).toMatchObject({ y: viewport.y, height: viewport.height });
    await app.scroll("id:" + list, viewport.height / 2);
    await app.drag("label:Scrollbar", { y: viewport.height });
    const end = app.layout("id:" + last)!;
    expect(end.y + end.height).toBe(viewport.y + viewport.height);
    if (panel === "folders") {
      await app.keyboard.press("Escape");
      await app.waitFor("id:folder-list", { state: "gone" });
    }
  }
  const top = app.layout("id:journal-list")!.y;
  await app.type("id:journal-filter", "摄影");
  await app.waitFor("label:Scrollbar", { state: "gone" });
  expect(app.layout("id:journal-entry-10")!.y).toBe(top);
  await app.keyboard.press("ctrl+a");
  await app.keyboard.press("Backspace");
  await app.waitFor("label:Scrollbar");
  expect(app.layout("id:journal-entry-12")!.y).toBe(top);
});

test("empty sources and journal share the toolbar inset and keep one line of space", async () => {
  const app = await open("./management-dialogs.tsx", { platform: "windows", width: 1280, height: 800, host: { params: { empty: true } } });
  await app.press("id:folders");
  await app.waitFor("输入路径或选择要索引的文件夹");
  expect(app.layout("id:folders-empty")!.x).toBe(app.layout("id:folder-path")!.x);
  expect(app.layout("id:folders-status")!.height).toBe(44);
  await app.keyboard.press("Escape");
  await app.press("id:journal");
  await app.waitFor("暂无索引变更记录");
  await app.type("id:journal-filter", "   ");
  expect(app.shows("暂无索引变更记录")).toBe(true);
  expect(app.layout("id:journal-empty")!.x).toBe(app.layout("id:journal-filter")!.x);
  expect(app.layout("id:journal-status")!.height).toBe(44);
});

test("a source error uses the empty row and journal recording off stays explicit", async () => {
  const app = await open("./management-dialogs.tsx", { platform: "windows", width: 1280, height: 800,
    host: { params: { empty: true, fail: true, off: true } } });
  await app.press("id:folders");
  await app.waitFor("无法读取文件夹源");
  expect(app.layout("id:folders-status")!.height).toBe(44);
  expect(app.shows("输入路径或选择要索引的文件夹")).toBe(false);
  await app.keyboard.press("Escape");
  await app.press("id:journal");
  await app.waitFor("开启记录后，新的索引变更会显示在这里。");
  expect(app.accessibility("id:journal-record")?.checked).toBe("false");
  await app.type("id:journal-filter", "report");
  expect(app.shows("开启记录后，新的索引变更会显示在这里。")).toBe(true);
});
