import { expect, open, test } from "nsh/test";

test("results scrollbar shows on the long listing and drags", async () => {
  const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale: "zh-CN" });
  await app.waitFor("id:result-row-0 >> nth=0");
  expect(app.layout("label:Scrollbar >> nth=0")).not.toBeNull();
  expect(app.viewStyle("label:Scrollbar >> nth=0")?.backgroundColor ?? null).toBeNull();
  await app.drag("label:Scrollbar >> nth=0", { y: 240 });
  await app.waitFor("id:result-row-0", { state: "gone" });
});

test("dragging the horizontal strip moves the headers with the overflowing columns", async () => {
  const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale: "zh-CN" });
  expect(app.layout("id:data-table-scrollbar")).toBeNull();
  for (const column of ["创建日期", "时长", "作者", "标签", "尺寸"]) {
    await app.rightClick("id:column-size");
    await app.press("role:menuitemcheckbox[" + column + "]");
  }
  await app.waitFor("id:data-table-scrollbar");
  expect(app.layout("id:data-table-scrollbar")!.height).toBe(12);
  const before = app.layout("id:column-modified")!.x;
  await app.drag("id:data-table-scrollbar", { x: 100 });
  expect(app.layout("id:column-modified")!.x).toBeLessThan(before);
});
