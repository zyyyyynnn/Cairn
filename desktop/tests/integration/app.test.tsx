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

test("the closed tab toast restores its search, history and place between other tabs", async () => {
  const app = await openApp({ clock: {} });
  await app.press("id:new-tab");
  await app.type("id:search-input", "Cairn");
  await app.press("id:category-doc");
  await app.press("id:match-case");
  await app.press("id:new-tab");
  await app.hover("id:search-tab-2");
  await app.press("id:close-tab-2");
  await app.clock!.runFor(250);
  expect(app.value("id:search-input")).toBe("");
  expect(app.accessibility("id:toast-2")?.role).toBe("status");
  await app.press("id:toast-action-2");
  expect(app.value("id:search-input")).toBe("Cairn");
  expect(app.accessibility("id:match-case")?.selected).toBe(true);
  expect(app.accessibility("id:category-doc")?.selected).toBe(true);
  expect(app.layout("id:search-tab-4")!.x).toBeLessThan(app.layout("id:search-tab-3")!.x);
  await app.keyboard.press("alt+left");
  expect(app.accessibility("id:category-all")?.selected).toBe(true);
  await app.clock!.runFor(250);
  expect(app.shows("id:toast-action-2")).toBe(false);
});

test("closed tab toasts pause on hover and reopen the chosen search once", async () => {
  const app = await openApp({ clock: {} });
  const clock = app.clock!;
  await app.waitFor("id:new-tab");
  clock.pause();
  for (const query of ["alpha", "beta", "gamma"]) {
    await app.keyboard.press("ctrl+t");
    await app.type("id:search-input", query);
    await app.keyboard.press("ctrl+w");
    await clock.runFor(250);
  }
  await app.hover("id:toast-action-4");
  await clock.runFor(300);
  await clock.fastForward(7000);
  const stack = app.layout("id:toast-stack")!;
  const actions = [2, 3, 4].map(id => app.layout("id:toast-action-" + id)!);
  expect(stack.height).toBeGreaterThan(actions.reduce((height, action) => height + action.height, 0));
  expect(stack.height).toBeLessThanOrEqual(150);
  await app.press("id:toast-action-3");
  expect(app.value("id:search-input")).toBe("beta");
  await clock.runFor(300);
  await app.press("id:toast-close-4");
  expect(app.value("id:search-input")).toBe("beta");
  await app.hover("id:search-input");
  await clock.runFor(300);
  await clock.fastForward(7000);
  await clock.runFor(250);
  expect(app.shows("id:toast-action-2")).toBe(false);
  await app.keyboard.press("ctrl+shift+t");
  expect(app.value("id:search-input")).toBe("gamma");
  await app.keyboard.press("ctrl+shift+t");
  expect(app.value("id:search-input")).toBe("alpha");
  await app.keyboard.press("ctrl+shift+t");
  expect(app.shows("id:search-tab-8")).toBe(false);
});

test("reduced-motion empty state, reveal, and Escape precedence over closed-tab toast", async () => {
  const app = await openApp({ reducedMotion: true, clock: {} });
  const clock = app.clock!;
  await app.waitFor("id:result-row-0");
  await app.waitFor("id:results-reveal", { state: "gone" });
  clock.pause();
  await app.type("id:search-input", "cairn-no-file-728a01d9fc494f0e");
  await clock.runFor(64);
  await app.waitFor("未找到匹配项，尝试其他关键词或路径");
  const body = app.layout("id:empty-results")!;
  const illustration = app.layout("id:empty-illustration")!;
  const message = app.layout("id:empty-message")!;
  expect(Math.abs(illustration.x + illustration.width / 2 - body.x - body.width / 2)).toBeLessThan(1);
  expect(Math.abs((illustration.y + message.y + message.height) / 2 - body.y - body.height / 2)).toBeLessThan(1);
  expect(illustration.y + illustration.height).toBeLessThan(message.y);
  expect(Math.abs(message.x + message.width / 2 - body.x - body.width / 2)).toBeLessThan(1);
  expect(app.accessibility("id:empty-results")!.name).toBe("未找到匹配项，尝试其他关键词或路径");
  expect(app.accessibility("id:empty-results")!.children.length).toBe(0);
  expect(app.layout("id:results-reveal")).toBeNull();
  await app.press("id:category-doc");
  await clock.runFor(16);
  await app.waitFor("id:results-reveal");
  expect(app.shows("未找到匹配项，尝试其他关键词或路径")).toBe(true);
  await clock.runFor(90);
  expect(app.layout("id:results-reveal")).toBeNull();

  await app.press("id:category-all");
  await app.keyboard.press("ctrl+f");
  await app.keyboard.press("ctrl+a");
  await app.keyboard.press("Backspace");
  await app.type("id:search-input", "original");
  await app.keyboard.press("ctrl+w");
  await clock.runFor(250);
  await app.type("id:search-input", "next");
  await app.press("id:brand-menu");
  await app.press("id:open-journal");
  await app.waitFor("id:journal-filter");
  await app.keyboard.press("Escape");
  await app.waitFor("id:journal-filter", { state: "gone" });
  await clock.runFor(250);
  expect(app.shows("id:toast-action-1")).toBe(true);
  await app.keyboard.press("Escape");
  await clock.runFor(250);
  expect(app.shows("id:toast-action-1")).toBe(false);
  expect(app.value("id:search-input")).toBe("next");
  await app.keyboard.press("ctrl+shift+t");
  expect(app.value("id:search-input")).toBe("original");
  await app.keyboard.press("ctrl+tab");
  expect(app.value("id:search-input")).toBe("next");
});

test("long titles keep the close button inset and leave fitting tabs stationary", async () => {
  const app = await openApp();
  await app.keyboard.press("ctrl+t");
  await app.type("id:search-input", "Cairn 索引测试目录和路径 2026 十月报告.docx");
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
