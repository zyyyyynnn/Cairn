import { expect, open, test } from "nsh/test";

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
