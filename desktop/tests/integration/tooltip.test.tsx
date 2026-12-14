import { expect, open, test } from "nsh/test";

test("status refresh and sidebar toggle tooltips show on hover", async () => {
  const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale: "zh-CN", clock: {} });
  await app.hover("id:refresh-results");
  await app.clock!.runFor(600);
  await app.waitFor("text:刷新");
  await app.hover("id:sidebar-toggle");
  await app.clock!.runFor(600);
  await app.waitFor("Ctrl+\\");
  const trigger = app.layout("id:sidebar-toggle")!;
  const shortcut = app.layout("label:Ctrl+\\")!;
  for (const glyph of ["Ctrl", "+", "\\"]) {
    const key = app.layout("text:" + glyph)!;
    expect(key.x).toBeGreaterThanOrEqual(shortcut.x);
    expect(key.x + key.width).toBeLessThanOrEqual(shortcut.x + shortcut.width);
    expect(key.clipped).toBe(false);
  }
  expect(shortcut.y).toBeGreaterThanOrEqual(trigger.y + trigger.height);
  expect(shortcut.clipped).toBe(false);
  await app.keyboard.press("ctrl+\\");
  await app.waitUntil(() => (app.layout("id:sidebar-seat")?.width ?? 0) < 1);
});

test("tooltip hides on pointer leave", async () => {
  const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale: "zh-CN", clock: {} });
  await app.hover("id:refresh-results");
  await app.clock!.runFor(600);
  await app.waitFor("text:刷新");
  await app.hover("id:search-input");
  await app.clock!.runFor(75);
  await app.waitFor("text:刷新", { state: "gone" });
});
