import { expect, test } from "nsh/test";
import { openApp } from "./harness";

test("long titles keep the close button inset and leave fitting tabs stationary", async () => {
  const app = await openApp();
  await app.keyboard.press("ctrl+t");
  const title = "Cairn 索引测试目录和路径 2026 十月报告.docx";
  await app.type("id:search-input", title);
  await app.waitUntil(() => app.accessibility("id:search-tab-2")?.label === title);
  const viewport = app.layout("id:tab-viewport")!;
  expect(app.shows("id:tab-scroll-right")).toBe(false);
  expect(app.layout("id:search-tab-2")!.width).toBe(180);
  for (const id of [2, 1]) {
    await app.hover("id:search-tab-" + id);
    await app.hover("id:close-tab-" + id);
    const tab = app.layout("id:search-tab-" + id)!;
    const close = app.layout("id:close-tab-" + id)!;
    expect(tab.x + tab.width - (close.x + close.width)).toBe(4);
    expect(close.height).toBe(16);
    expect(close.width).toBe(close.height);
    expect(app.layout("id:search-tab-1")!.x).toBe(viewport.x);
    const last = app.layout("id:search-tab-2")!;
    expect(last.x + last.width).toBe(viewport.x + viewport.width);
  }
  await app.press("id:close-tab-1");
  await app.waitFor("id:search-tab-1", { state: "gone" });
  expect(app.shows("id:search-tab-2")).toBe(true);
});

test("tab overflow navigation reveals active tab and new-tab hover tracks movement", async () => {
  const app = await openApp({ clock: {} });
  const add = "id:new-tab";
  const fill = () => app.viewStyle(add)?.backgroundColor;
  await app.hover("id:search-input");
  const resting = fill();
  await app.hover(add);
  const hovered = fill();
  expect(hovered).not.toEqual(resting);
  let previousAdd = app.layout(add)!;
  let lastTab = 1;
  while (!app.layout("id:tab-scroll-right")) {
    await app.hover(add);
    await app.press(add);
    lastTab++;
    const currentAdd = app.layout(add)!;
    expect(currentAdd.x).toBeGreaterThanOrEqual(previousAdd.x);
    previousAdd = currentAdd;
    if (!app.layout("id:tab-scroll-right")) expect(fill()).toEqual(resting);
  }
  await app.waitFor("id:tab-scroll-left");
  expect(app.layout("id:search-tab-" + lastTab)?.clipped).toBe(false);
  const addBounds = app.layout(add)!;
  const right = app.layout("id:tab-scroll-right")!;
  expect(addBounds.clipped).toBe(false);
  const left = app.layout("id:tab-scroll-left")!;
  const list = app.layout("id:tab-viewport")!;
  const side = app.layout("id:sidebar-toggle")!.height;
  for (const button of [left, addBounds, right, app.layout("id:refresh-results")!]) {
    expect(button.width).toBe(side);
    expect(button.height).toBe(side);
  }
  expect(left.x + left.width).toBeLessThanOrEqual(list.x);
  expect(list.x + list.width).toBeLessThanOrEqual(addBounds.x);
  expect(addBounds.x + addBounds.width).toBeLessThanOrEqual(right.x);
  expect(app.enabled("id:tab-scroll-right")).toBe(false);
  await app.press("id:tab-scroll-left");
  await app.waitUntil(() => app.enabled("id:tab-scroll-right"));
  await app.press("id:tab-scroll-right");
  await app.waitUntil(() => !app.enabled("id:tab-scroll-right"));
  await app.hover(add);
  await app.press(add);
  const dockedTab = lastTab + 1;
  await app.waitFor("id:search-tab-" + dockedTab);
  expect(app.layout(add)).toEqual(addBounds);
  expect(app.layout("id:search-tab-" + dockedTab)?.clipped).toBe(false);
  expect(fill()).toEqual(hovered);
  await app.hover("id:search-input");
  expect(fill()).toEqual(resting);
  await app.keyboard.press("ctrl+w");
  await app.press("id:tab-scroll-left");
  await app.hover("id:search-tab-1");
  await app.press("id:close-tab-1");
  await app.waitFor("id:search-tab-1", { state: "gone" });
  await app.keyboard.press("ctrl+w");
  await app.waitFor("id:search-tab-" + lastTab, { state: "gone" });
});

test("toolbar, tab, history, and refresh interactions preserve query editing", async () => {
  const app = await openApp({ clock: {} });
  for (const button of ["id:sidebar-toggle", "id:match-case"]) {
    await app.type("id:search-input", "cairn");
    await app.keyboard.press("ctrl+a");
    await app.drag(button, { x: 0, y: 56 });
    await app.keyboard.press("Backspace");
    expect(app.value("id:search-input")).toBe("");
  }
  await app.keyboard.press("Tab");
  await app.keyboard.press("Space");
  expect(app.accessibility("id:match-case")?.selected).toBe(true);

  await app.press("id:new-tab");
  await app.type("id:search-input", "cairn");
  await app.keyboard.press("ctrl+a");
  for (const button of ["id:new-tab", "id:search-tab-2", "id:close-tab-2"]) {
    await app.drag(button, { x: 0, y: 56 });
  }
  await app.keyboard.press("Backspace");
  expect(app.value("id:search-input")).toBe("");

  await app.type("id:search-input", "docs");
  await app.press("id:category-doc");
  await app.keyboard.press("ctrl+f");
  await app.keyboard.press("ctrl+a");
  await app.press("role:button[后退]");
  expect(app.accessibility("id:category-all")?.selected).toBe(true);
  await app.press("role:button[前进]");
  expect(app.accessibility("id:category-doc")?.selected).toBe(true);
  await app.press("id:refresh-results");
  await app.keyboard.press("Backspace");
  expect(app.value("id:search-input")).toBe("");
});

for (const reducedMotion of [false, true]) {
  test("rapid switching restores input during a transition, reduced motion " + reducedMotion, async () => {
    const app = await openApp({ reducedMotion, clock: {} });
    const clock = app.clock!;
    await app.type("id:search-input", "first");
    await app.keyboard.press("ctrl+t");
    await app.type("id:search-input", "second");
    clock.pause();
    await app.keyboard.press("ctrl+tab");
    await clock.runFor(16);
    expect(app.value("id:search-input")).toBe("first");
    await app.keyboard.press("ctrl+shift+tab");
    await clock.runFor(16);
    expect(app.value("id:search-input")).toBe("second");
    const tableX = () => app.layout("id:results-table")!.x;
    const inputOffset = () => app.layout("id:search-input")!.x - tableX();
    const pathX = () => app.layout("id:column-path")!.x;
    const inset = inputOffset();
    const start = tableX();
    const startPath = pathX();
    await app.press("id:sidebar-toggle");
    await clock.runFor(48);
    const turningPoint = tableX();
    const turningPath = pathX();
    expect(Math.abs(inputOffset() - inset)).toBeLessThan(1);
    expect(turningPoint).toBeLessThan(start);
    expect(turningPath).toBeLessThan(startPath);
    if (reducedMotion) expect(turningPoint).toBe(4);
    else expect(turningPoint).toBeGreaterThan(4);
    await app.press("id:sidebar-toggle");
    await clock.runFor(48);
    expect(tableX()).toBeGreaterThan(turningPoint);
    expect(pathX()).toBeGreaterThan(turningPath);
    if (!reducedMotion) {
      expect(tableX()).toBeLessThan(start);
      expect(pathX()).toBeLessThan(startPath);
    }
    expect(Math.abs(inputOffset() - inset)).toBeLessThan(1);
    await clock.runFor(152);
    expect(app.layout("id:sidebar-seat")?.width).toBe(208);
    expect(tableX()).toBe(start);
    expect(pathX()).toBe(startPath);
    expect(app.value("id:search-input")).toBe("second");
  });
}
