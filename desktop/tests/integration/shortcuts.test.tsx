import { expect, open, test } from "nsh/test";

const options = { platform: "windows", width: 1280, height: 800, locale: "zh-CN" } as const;
const field = "id:search-input";

test("the search hint follows focus and typing without intercepting the search command", async () => {
  const app = await open("../../App.tsx", options);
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
});

test("the search scope menu owns Escape and prevents shortcuts changing the query behind it", async () => {
  const app = await open("../../App.tsx", options);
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

test("sort shortcuts switch columns and leave the recycle bin on supported sorts", async () => {
  const app = await open("../../App.tsx", options);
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
});

test("zoom scales search and results together and keeps the title bar fixed", async () => {
  const app = await open("../../App.tsx", options);
  await app.type(field, "Cairn");
  await app.waitFor("id:result-row-0");
  const heights = () => [field, "id:result-row-0", "id:category-doc", "id:document-tabs"].map(id => app.layout(id)!.height);
  const normal = heights();
  await app.keyboard.press("ctrl+=");
  const large = heights();
  expect(large[0]).toBeGreaterThan(normal[0]);
  expect(large[1]).toBeGreaterThan(normal[1]);
  expect(large[2]).toBeGreaterThan(normal[2]);
  expect(large[3]).toBe(normal[3]);
  await app.keyboard.press("ctrl+shift+=");
  expect(heights()).toEqual(large);
  await app.keyboard.press("ctrl+-");
  expect(heights()).toEqual(normal);
  await app.keyboard.press("ctrl+-");
  expect(heights()[1]).toBeLessThan(normal[1]);
  await app.keyboard.press("ctrl+0");
  expect(heights()).toEqual(normal);
});

test("Escape clears the bin filter then returns to the saved search before hiding", async () => {
  const app = await open("../../App.tsx", options);
  await app.type(field, "Cairn");
  await app.press("id:category-bin");
  await app.type(field, "tmp");
  if (app.shows("id:toast-hotkey")) {
    await app.keyboard.press("Escape");
    await app.waitFor("id:toast-hotkey", { state: "gone" });
    expect(app.value(field)).toBe("tmp");
  }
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
