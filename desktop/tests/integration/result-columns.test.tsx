import { expect, test } from "nsh/test";
import { openApp } from "./harness";

test("columns, sorting, recycle bin header switch, and scrollbars", async () => {
  const app = await openApp();
  await app.waitFor("id:result-row-0 >> nth=0");
  const field = () => app.layout("id:search-input")!;
  const { x, y, height } = field();
  for (const category of ["bin", "all"]) {
    await app.press("id:category-" + category);
    expect(field()).toMatchObject({ x, y, height });
  }

  expect(app.layout("id:data-table-scrollbar")).toBeNull();
  await app.press("id:column-size");
  await app.waitFor("id:sort-size-asc");
  const arrow = app.layout("id:sort-size-asc")!;
  await app.press("id:column-size");
  await app.waitFor("id:sort-size-desc");
  expect(app.layout("id:sort-size-desc")).toEqual(arrow);
  await app.rightClick("id:column-size");
  expect(app.accessibility("role:menuitemcheckbox[名称]")).toMatchObject({ checked: "true", disabled: true });
  await app.press("role:menuitem[反向排序]");
  await app.waitFor("id:sort-size-asc");
  await app.rightClick("id:column-name");
  await app.press("role:menuitemcheckbox[创建日期]");
  await app.waitFor("id:column-created");
  await app.press("id:category-bin");
  await app.waitFor("删除日期");
  await app.waitFor("id:match-case", { state: "gone" });
  await app.press("id:category-all");
  await app.waitFor("id:column-created");

  await app.waitFor("id:result-row-0 >> nth=0");
  expect(app.layout("label:Scrollbar >> nth=0")).not.toBeNull();
  expect(app.viewStyle("label:Scrollbar >> nth=0")?.backgroundColor ?? null).toBeNull();
  await app.drag("label:Scrollbar >> nth=0", { y: 240 });
  await app.waitFor("id:result-row-0", { state: "gone" });

  for (const column of ["时长", "作者", "标签", "尺寸"]) {
    await app.rightClick("id:column-size");
    await app.press("role:menuitemcheckbox[" + column + "]");
  }
  await app.waitFor("id:data-table-scrollbar");
  expect(app.layout("id:data-table-scrollbar")!.height).toBe(12);
  const before = app.layout("id:column-modified")!.x;
  await app.drag("label:Scrollbar >> nth=1", { x: 100 });
  expect(app.layout("id:column-modified")!.x).toBeLessThan(before);
});

test("column resize boundaries and drag-reorder persist across tab switches", async () => {
  const app = await openApp();
  const position = (key: string) => app.layout("id:column-" + key)!;
  const x = (key: string) => position(key).x;
  const original = ["name", "path", "size", "modified"].map(x);
  await app.drag("id:resize:name", { x: 48 });
  expect(x("name")).toBe(original[0]);
  expect(Math.round(x("path") - original[1])).toBe(48);
  expect(x("size")).toBe(original[2]);
  expect(x("modified")).toBe(original[3]);
  await app.drag("id:resize:path", { x: 100 });
  expect(Math.round(x("modified") - x("size"))).toBe(84);
  expect(x("modified")).toBe(original[3]);
  await app.drag("id:resize:path", { x: -24 });
  expect(Math.round(x("modified") - x("size"))).toBe(108);
  await app.rightClick("id:column-path");
  await app.press("id:context-menu-item-1");
  await app.waitFor("id:column-path", { state: "gone" });
  const size = x("size"), date = x("modified");
  await app.drag("id:resize:name", { x: 16 });
  expect(Math.round(x("size") - size)).toBe(16);
  expect(x("modified")).toBe(date);

  const dateCol = position("modified"), sizeCol = position("size");
  expect(dateCol.x).toBeGreaterThan(sizeCol.x);
  await app.drag("id:column-modified", { x: sizeCol.x - dateCol.x - dateCol.width / 2 + 12 });
  expect(position("modified").x).toBeLessThan(position("size").x);
  const sizeRight = position("size").x + position("size").width;
  const sizeLeft = position("size").x;
  await app.drag("id:resize:modified", { x: 16 });
  expect(Math.round(position("size").x - sizeLeft)).toBe(16);
  expect(position("size").x + position("size").width).toBe(sizeRight);
  expect(app.layout("id:resize:size")).toBeNull();
  await app.keyboard.press("ctrl+t");
  await app.keyboard.press("ctrl+w");
  expect(position("modified").x).toBeLessThan(position("size").x);
});

test("header hover aligns with the first location and clears over the resize handle", async () => {
  const app = await openApp();
  const location = app.layout("id:category-all")!;
  const table = app.layout("id:results-table")!;
  const divider = app.layout("id:resize:name")!;
  const label = app.layout("id:column-name")!;
  const fill = () => app.viewStyle("id:header-fill-name")?.backgroundColor;
  const resting = fill();
  await app.hover("id:column-name");
  const face = app.layout("id:header-fill-name")!;
  const arrow = app.layout("id:sort-name-asc")!;
  expect(face).toMatchObject({ x: table.x + 4, y: location.y, height: location.height });
  expect(face.y + face.height + 4).toBe(table.y + divider.height);
  expect(label.y + label.height / 2).toBe(location.y + location.height / 2);
  expect(Math.abs(face.x + face.width - (divider.x + divider.width / 2))).toBeLessThan(0.001);
  expect(arrow.x + arrow.width).toBe(divider.x);
  expect(fill()).not.toBe(resting);
  await app.hover("id:resize:name");
  expect(fill()).toBe(resting);
  expect(app.layout("id:column-name")).toEqual(label);
});
