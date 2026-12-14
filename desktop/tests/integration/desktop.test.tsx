import { expect, open, test } from "nsh/test";

const options = { platform: "windows", width: 1280, height: 800 } as const;

test("the default close action hides the search window and keeps it alive", async () => {
  const app = await open("../../App.tsx", options);
  await app.waitFor("id:search-input");
  const window = app.window("main");
  await window.pressClose();
  await app.waitUntil(() => window.state()?.visible === false);
  expect(app.windowIds()).toContain("main");
});

test("tray restore preserves the exact vertical position after paging and partial scrolling", async () => {
  const app = await open("../tray-window.tsx", { ...options, host: {} });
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

test("the close preference survives a new window", async () => {
  const app = await open("../../App.tsx", options);
  await app.press("id:brand-menu");
  await app.waitFor("id:brand-close");
  expect(app.shows("id:brand-autostart")).toBe(false);
  await app.press("id:brand-close");
  expect(app.accessibility("id:brand-close-tray")?.checked).toBe("true");
  await app.press("id:brand-close-exit");
  await app.waitFor("id:brand-close", { state: "gone" });
  const reopened = await open("../../App.tsx", { ...options, storage: app.storage() });
  await reopened.press("id:brand-menu");
  await reopened.press("id:brand-close");
  expect(reopened.accessibility("id:brand-close-exit")?.checked).toBe("true");
});
