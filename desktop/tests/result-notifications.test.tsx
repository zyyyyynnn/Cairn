import { expect, open, test } from "nsh/test";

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
