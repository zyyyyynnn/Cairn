import { expect, test } from "nsh/test";
import { openApp } from "./harness";

const field = "id:search-input";

test("keyboard focus hints, tooltips, and modal shortcut isolation", async () => {
  const app = await openApp({ clock: {} });
  await app.waitFor(field);
  expect(app.shows("id:search-shortcut")).toBe(false);
  await app.keyboard.press("Tab");
  await app.waitFor("id:search-shortcut");
  await app.keyboard.press("ctrl+f");
  await app.waitFor("id:search-shortcut", { state: "gone" });
  await app.type(field, "Cairn");
  await app.keyboard.press("Tab");
  expect(app.shows("id:search-shortcut")).toBe(false);
  await app.keyboard.press("ctrl+f");
  await app.keyboard.press("Backspace");
  expect(app.value(field)).toBe("");

  await app.hover("id:refresh-results");
  await app.clock!.runFor(600);
  await app.waitFor("text:刷新");
  await app.hover("id:match-case");
  await app.clock!.runFor(600);
  await app.waitFor("Ctrl+I");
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
  await app.clock!.runFor(250);
  await app.waitUntil(() => (app.layout("id:sidebar-seat")?.width ?? 0) < 1);

  const brandTrigger = "id:brand-menu";
  const bounds = app.layout(brandTrigger);
  for (const key of ["ctrl+,", "alt+,"]) {
    await app.keyboard.press(key);
    await app.waitFor("id:open-folders");
    expect(app.accessibility(brandTrigger)?.expanded).toBe(true);
    expect(app.layout(brandTrigger)).toEqual(bounds);
    await app.keyboard.press("Escape");
    await app.waitFor("id:open-folders", { state: "gone" });
    expect(app.accessibility(brandTrigger)?.expanded).toBe(false);
  }

  await app.type(field, "Cairn");
  await app.press("id:scope-select");
  await app.waitFor("id:scope-manage");
  await app.keyboard.press("ctrl+t");
  await app.keyboard.press("ctrl+3");
  await app.keyboard.press("Escape");
  await app.waitFor("id:scope-manage", { state: "gone" });
  expect(app.value(field)).toBe("Cairn");
  expect(app.shows("id:sort-name-asc")).toBe(true);
});

test("sort shortcuts, zoom presets, and layered Escape behavior", async () => {
  const app = await openApp();
  await app.waitFor(field);
  for (const [key, sort] of [["2", "path-asc"], ["2", "path-desc"], ["3", "size-asc"],
    ["4", "modified-asc"], ["1", "name-asc"], ["5", "created-asc"], ["6", "ext"]]) {
    await app.keyboard.press("ctrl+" + key);
    await app.waitFor("id:sort-" + sort);
  }
  await app.press("id:category-bin");
  await app.waitFor("id:sort-modified-desc");
  await app.keyboard.press("ctrl+3");
  await app.keyboard.press("ctrl+5");
  await app.keyboard.press("ctrl+6");
  expect(app.shows("id:sort-size-asc")).toBe(true);
  expect(app.shows("id:sort-ext")).toBe(false);
  await app.press("id:category-all");

  await app.type(field, "Cairn");
  await app.waitFor("id:result-row-0");
  const heights = () => [field, "id:result-row-0", "id:category-doc", "id:document-tabs"].map(id => app.layout(id)!.height);
  const normal = heights();
  await app.press("id:brand-menu");
  await app.press("id:brand-zoom");
  expect(app.accessibility("id:brand-zoom-standard")?.checked).toBe("true");
  await app.press("id:brand-zoom-compact");
  await app.waitFor("id:brand-zoom", { state: "gone" });
  expect(heights()[0]).toBeLessThan(normal[0]);
  await app.keyboard.press("ctrl+=");
  expect(heights()).toEqual(normal);
  await app.keyboard.press("ctrl+=");
  const large = heights();
  expect(large[0]).toBeGreaterThan(normal[0]);
  expect(large[1]).toBeGreaterThan(normal[1]);
  expect(large[2]).toBeGreaterThan(normal[2]);
  expect(large[3]).toBe(normal[3]);
  await app.press("id:brand-menu");
  await app.press("id:brand-zoom");
  expect(app.accessibility("id:brand-zoom-relaxed")?.checked).toBe("true");
  await app.keyboard.press("Escape");
  await app.keyboard.press("Escape");
  await app.keyboard.press("ctrl+shift+=");
  expect(heights()).toEqual(large);
  await app.keyboard.press("ctrl+-");
  expect(heights()).toEqual(normal);
  await app.keyboard.press("ctrl+-");
  expect(heights()[1]).toBeLessThan(normal[1]);
  await app.keyboard.press("ctrl+0");
  expect(heights()).toEqual(normal);

  await app.press("id:category-bin");
  await app.type(field, "tmp");
  await app.keyboard.press("Escape");
  expect(app.value(field)).toBe("");
  await app.keyboard.press("Escape");
  expect(app.value(field)).toBe("Cairn");
  await app.waitFor("id:result-row-0");
  await app.keyboard.press("Escape");
  expect(app.value(field)).toBe("");
  expect(app.window("main").state()?.visible).toBe(true);
  await app.keyboard.press("Escape");
  await app.waitUntil(() => app.window("main").state()?.visible === false);
});

test("tooltip hides on pointer leave", async () => {
  const app = await openApp({ clock: {} });
  await app.hover("id:refresh-results");
  await app.clock!.runFor(600);
  await app.waitFor("text:刷新");
  await app.hover("id:search-input");
  await app.clock!.runFor(75);
  await app.waitFor("text:刷新", { state: "gone" });
});
