import { expect, test } from "nsh/test";
import { hasSelectedResult } from "../selection";
import { openApp } from "./harness";

test("table navigation, per-tab paging, and outside click selection clearing", async () => {
  const app = await openApp();
  const row = "id:result-row-0 >> nth=0";
  await app.waitFor(row);
  const selected = () => hasSelectedResult(app.accessibility("id:results-table")!);

  await app.keyboard.press("down");
  await app.waitFor("id:selected-count");
  expect(selected()).toBe(true);
  await app.keyboard.press("pagedown");
  await app.waitUntil(() => !app.layout("id:result-row-0") || app.layout("id:result-row-0")!.clipped);
  await app.keyboard.press("home");
  await app.waitFor("id:result-row-0");
  await app.keyboard.press("f3");
  await app.waitFor("id:selected-count", { state: "gone" });
  await app.keyboard.press("up");
  await app.waitFor("id:selected-count");
  await app.keyboard.press("alt+d");
  await app.waitFor("id:selected-count", { state: "gone" });

  await app.press(row);
  for (let i = 0; i < 8; i++) await app.keyboard.press("pagedown");
  const anchor = "id:result-row-175";
  await app.waitFor(anchor);
  const before = app.layout(anchor)!;
  expect(before.clipped).toBe(false);
  expect(selected()).toBe(true);
  await app.keyboard.press("ctrl+t");
  await app.waitFor("id:result-row-0");
  expect(app.layout("id:selected-count")).toBeNull();
  await app.keyboard.press("ctrl+shift+tab");
  await app.waitFor(anchor);
  const restored = app.layout(anchor)!;
  expect(Math.abs(restored.y - before.y)).toBeLessThan(28);
  expect(selected()).toBe(true);
  await app.keyboard.press("ctrl+tab");
  await app.waitFor("id:result-row-0");
  expect(app.layout(anchor)).toBeNull();

  await app.press(row);
  expect(selected()).toBe(true);
  await app.rightClick(row);
  await app.waitFor("role:menu");
  await app.keyboard.press("Escape");
  await app.waitFor("role:menu", { state: "gone" });
  expect(selected()).toBe(true);
  for (const target of ["id:search-input", "id:sidebar-seat", "id:status-bar", "id:column-size"]) {
    await app.press(row);
    expect(selected()).toBe(true);
    await app.drag(target, { x: 0, y: 0 });
    expect(selected()).toBe(false);
  }
});

test("an input method composition blocks result commands until it is cancelled", async () => {
  const app = await openApp();
  await app.waitFor("id:result-row-0");
  await app.press("id:result-row-0");
  await app.compose("id:search-input", "husky");
  await app.keyboard.press("Delete");
  expect(app.layout("id:confirmation")).toBeNull();
  await app.keyboard.press("F2");
  expect(app.layout("id:rename-result")).toBeNull();
  await app.compose("id:search-input", "");
  await app.press("id:result-row-0");
  await app.keyboard.press("Delete");
  await app.waitFor("id:confirmation");
  await app.press("id:confirm-cancel");
  await app.waitFor("id:confirmation", { state: "gone" });
});

test("results reveal lifecycle, sort interruption, and excess content terms notice", async () => {
  const app = await openApp({ clock: {} });
  const clock = app.clock!;
  await app.waitFor("id:result-row-0");
  await app.waitFor("id:results-reveal", { state: "gone" });
  clock.pause();
  await app.keyboard.press("ctrl+t");
  await clock.runFor(16);
  await app.waitFor("id:results-reveal");
  expect(app.shows("id:result-row-0")).toBe(true);
  await app.keyboard.press("ctrl+w");
  expect(app.shows("id:result-row-0")).toBe(true);
  expect(app.layout("id:results-reveal")).toBeNull();

  await app.press("id:refresh-results");
  await clock.runFor(16);
  await app.waitFor("id:results-reveal");
  expect(app.layout("id:results-reveal")!.y).toBe(app.layout("id:result-row-0")!.y);
  await app.rightClick("id:result-row-0");
  await app.waitFor("id:context-menu-item-0");
  await app.keyboard.press("Escape");
  await app.press("id:column-size");
  await clock.runFor(16);
  await app.waitFor("id:sort-size-asc");
  expect(app.layout("id:results-reveal")).toBeNull();

  await app.press("id:result-row-0");
  await app.waitFor("id:selected-count");
  await app.type("id:search-input", Array.from({ length: 17 }, (_, i) => "content:t" + i).join(" "));
  await clock.runFor(64);
  await app.waitFor("id:empty-message");
  expect(app.accessibility("id:empty-results")!.name).toBe("内容搜索最多支持 \u206816\u2069 个关键词，请减少关键词");
  expect(app.layout("id:result-retry")).toBeNull();
  expect(app.layout("id:selected-count")).toBeNull();
  expect(app.layout("id:result-row-0")).toBeNull();
  await app.keyboard.press("ctrl+a");
  await app.keyboard.press("Backspace");
  await clock.runFor(64);
  await app.waitFor("id:result-row-0");
  expect(app.layout("id:empty-results")).toBeNull();
});
