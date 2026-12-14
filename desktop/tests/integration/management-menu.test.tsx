import { expect, open, test } from "nsh/test";

const options = { platform: "windows", width: 1280, height: 800, locale: "zh-CN" } as const;

test("brand menu is 128 wide with 24 high rows, checked language and growth in English", async () => {
  const app = await open("../../App.tsx", options);
  await app.press("id:brand-menu");
  await app.waitFor("id:open-folders");
  // Row width excludes the popup border and DPI-rounded insets.
  const brandRowWidth = app.layout("id:open-folders")?.width ?? 0;
  expect(brandRowWidth).toBeGreaterThanOrEqual(116);
  expect(brandRowWidth).toBeLessThanOrEqual(119);
  const brandRowHeight = app.layout("id:open-folders")?.height ?? 0;
  expect(brandRowHeight).toBeGreaterThanOrEqual(24);
  expect(brandRowHeight).toBeLessThanOrEqual(25);
  const labelX = app.layout("text:文件夹源")!.x;
  for (const label of ["界面主题", "排除与忽略", "索引设置", "关于与更新"]) {
    expect(Math.abs(app.layout("text:" + label)!.x - labelX)).toBeLessThan(1);
  }
  await app.press("id:brand-language");
  await app.waitFor("id:brand-language-zh-CN");
  expect(app.accessibility("id:brand-language-system")?.checked).toBe("true");
  await app.press("id:brand-language-en-US");
  await app.waitFor("id:open-folders", { state: "gone" });
  await app.press("id:brand-menu");
  await app.press("id:brand-language");
  await app.waitFor("id:brand-language-en-US");
  expect(app.accessibility("id:brand-language-en-US")?.checked).toBe("true");
  expect((app.layout("id:open-folders")?.width ?? 0) > 118).toBe(true);
  await app.keyboard.press("Escape");
  await app.waitFor("id:brand-language-en-US", { state: "gone" });
  await app.keyboard.press("Escape");
  await app.waitFor("id:open-folders", { state: "gone" });
});

test("search preferences and result columns survive a new window", async () => {
  const first = await open("../../App.tsx", options);
  await first.press("id:brand-menu");
  await first.press("id:brand-exclude-ignore");
  await first.waitFor("id:brand-ignoreWhitespace");
  for (const key of ["excludeHidden", "excludeSystem", "ignorePunctuation", "ignoreWhitespace", "ignoreDiacritics"]) {
    expect(first.accessibility("id:brand-" + key)?.checked).toBe("false");
  }
  await first.press("id:brand-ignoreWhitespace");
  expect(first.accessibility("id:brand-ignoreWhitespace")?.checked).toBe("true");
  await first.press("id:brand-excludeHidden");
  expect(first.accessibility("id:brand-excludeHidden")?.checked).toBe("true");
  await first.press("id:brand-excludeHidden");
  expect(first.accessibility("id:brand-excludeHidden")?.checked).toBe("false");
  await first.keyboard.press("Escape");
  await first.waitFor("id:brand-ignoreWhitespace", { state: "gone" });
  await first.keyboard.press("Escape");
  await first.waitFor("id:open-folders", { state: "gone" });
  await first.press("id:column-size");
  await first.waitFor("id:sort-size-asc");
  await first.drag("id:resize:name", { x: 36 });
  const position = first.layout("id:column-path")!.x;
  await first.press("id:brand-menu");
  await first.press("id:brand-language");
  await first.press("id:brand-language-en-US");
  await first.waitFor("id:open-folders", { state: "gone" });
  const reopened = await open("../../App.tsx", { ...options, storage: first.storage() });
  await reopened.waitFor("id:sort-size-asc");
  expect(reopened.layout("id:column-path")!.x).toBe(position);
  await reopened.press("id:brand-menu");
  await reopened.press("id:brand-exclude-ignore");
  await reopened.waitFor("id:brand-ignoreWhitespace");
  expect(reopened.accessibility("id:brand-ignoreWhitespace")?.checked).toBe("true");
  await reopened.keyboard.press("Escape");
  await reopened.waitFor("id:brand-ignoreWhitespace", { state: "gone" });
  await reopened.press("id:brand-language");
  expect(reopened.accessibility("id:brand-language-en-US")?.checked).toBe("true");
});

test("journal kind menu is content sized, checks the active kind and closes with Escape", async () => {
  const app = await open("../../App.tsx", options);
  await app.press("id:brand-menu");
  await app.press("id:open-journal");
  await app.waitFor("id:journal-filter");
  await app.press("id:journal-kind-trigger");
  await app.waitFor("id:journal-kind-overflow_rescan");
  const width = app.layout("id:journal-kind-overflow_rescan")?.width ?? 0;
  expect(width).toBeGreaterThan(60);
  expect(width).toBeLessThan(120);
  expect(app.accessibility("id:journal-kind-all")?.checked).toBe("true");
  await app.press("id:journal-kind-renamed");
  await app.waitFor("id:journal-kind-renamed", { state: "gone" });
  await app.press("id:journal-kind-trigger");
  await app.waitFor("id:journal-kind-renamed");
  expect(app.accessibility("id:journal-kind-renamed")?.checked).toBe("true");
  expect(app.accessibility("id:journal-kind-all")?.checked).toBe("false");
  await app.keyboard.press("Escape");
  await app.waitFor("id:journal-kind-renamed", { state: "gone" });
  await app.keyboard.press("Escape");
  await app.waitFor("id:journal-filter", { state: "gone" });
});

test("result and header menus are content sized and close with Escape", async () => {
  const app = await open("../../App.tsx", options);
  await app.waitFor("id:result-row-0 >> nth=0");
  await app.press("id:result-row-0 >> nth=0");
  await app.rightClick("id:result-row-0 >> nth=0");
  await app.waitFor("打开所在文件夹");
  const resultWidth = app.layout("id:context-menu-item-2")?.width ?? 0;
  expect(resultWidth).toBeGreaterThan(60);
  expect(resultWidth).toBeLessThan(400);
  await app.keyboard.press("Escape");
  await app.waitFor("打开所在文件夹", { state: "gone" });
  await app.rightClick("id:column-size");
  await app.waitFor("反向排序");
  const headerWidth = app.layout("id:context-menu-item-0")?.width ?? 0;
  expect(headerWidth).toBeGreaterThan(60);
  expect(headerWidth).toBeLessThan(200);
  expect(app.accessibility("id:context-menu-item-0")?.checked).toBe("true");
  const reverse = app.layout("text:反向排序")!;
  const firstColumnLabel = app.layout("text:名称 >> nth=1")!;
  expect(Math.abs(reverse.x - firstColumnLabel.x)).toBeLessThan(2);
  await app.keyboard.press("Escape");
  await app.waitFor("反向排序", { state: "gone" });
});

test("header menu follows the pointer with the sidebar open and collapsed", async () => {
  const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale: "zh-CN", clock: {} });
  const nearPointer = async (column: string) => {
    const header = app.layout("id:column-" + column)!;
    const centerX = header.x + header.width / 2;
    const centerY = header.y + header.height / 2;
    await app.rightClick("id:column-" + column);
    await app.waitFor("反向排序");
    const item = app.layout("id:context-menu-item-0")!;
    expect(Math.abs(item.x - centerX)).toBeLessThan(20);
    expect(item.y).toBeGreaterThanOrEqual(centerY - 6);
    expect(item.y).toBeLessThan(centerY + 40);
    await app.keyboard.press("Escape");
    await app.waitFor("反向排序", { state: "gone" });
  };
  await nearPointer("size");
  const clock = app.clock!;
  clock.pause();
  await app.press("id:sidebar-toggle");
  await clock.runFor(200);
  await app.waitUntil(() => (app.layout("id:sidebar-seat")?.width ?? 0) < 1);
  expect(app.layout("id:results-table")!.x).toBeLessThanOrEqual(8);
  await nearPointer("size");
});

test("the rightmost column menu keeps its configured margin inside the client", async () => {
  const app = await open("../../App.tsx", options);
  const client = app.layout("id:search-window")!;
  await app.rightClick("id:column-modified");
  await app.waitFor("反向排序");
  const item = app.layout("id:context-menu-item-0")!;
  expect(item.x + item.width).toBeLessThanOrEqual(client.x + client.width - 8);
  const scale = app.window("main").state()!.scaleFactor;
  const panel = app.layout("role:menu")!;
  expect(Math.round((client.x + client.width - panel.x - panel.width) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  expect(Math.round((panel.x - client.x) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
});

test("the bottom row menu keeps its last action visible", async () => {
  const app = await open("../../App.tsx", options);
  await app.waitFor("id:result-row-0");
  const client = app.layout("id:search-window")!;
  const table = app.layout("id:results-table")!;
  let bottomIndex = -1;
  let bottomY = -1;
  for (let index = 0; index < 40; index++) {
    const row = app.layout("id:result-row-" + index);
    if (row && row.y > bottomY && row.y + row.height <= table.y + table.height) {
      bottomY = row.y;
      bottomIndex = index;
    }
  }
  expect(bottomIndex).toBeGreaterThanOrEqual(0);
  const bottomRow = app.layout("id:result-row-" + bottomIndex)!;
  await app.rightClick("id:result-row-" + bottomIndex);
  await app.waitFor("打开所在文件夹");
  const firstItem = app.layout("id:context-menu-item-0")!;
  const lastItem = app.layout("role:menuitem[属性]")!;
  expect(lastItem.y + lastItem.height).toBeLessThanOrEqual(client.y + client.height - 8);
  const scale = app.window("main").state()!.scaleFactor;
  const panel = app.layout("role:menu")!;
  expect(Math.round((client.y + client.height - panel.y - panel.height) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  expect(firstItem.y).toBeLessThan(bottomRow.y + bottomRow.height);
  await app.keyboard.press("Escape");
  await app.waitFor("打开所在文件夹", { state: "gone" });
});

test("query icon buttons match the sidebar toggle's hover fill and size", async () => {
  const app = await open("../../App.tsx", options);
  await app.type("id:search-input", "cairn");
  const hover = async (target: string) => {
    await app.hover(target);
    const { width, height } = app.layout(target)!;
    const fill = app.viewStyle(target)?.backgroundColor ?? null;
    expect(fill).not.toBeNull();
    expect(width).toBe(height);
    return { width, fill };
  };
  const reference = await hover("id:sidebar-toggle");
  expect(await hover("id:scope-select")).toEqual(reference);
  expect(await hover("label:清空搜索")).toEqual(reference);
  const edge = { position: { x: -1, y: reference.width / 2 } };
  await app.press("label:清空搜索", edge);
  expect(app.value("id:search-input")).toBe("");
  await app.press("id:scope-select", edge);
  await app.waitFor("id:scope-manage");
});

test("rightmost menu panel is wider in English and still inside the client", async () => {
  const panelWidths: number[] = [];
  for (const locale of ["zh-CN", "en-US"]) {
    const app = await open("../../App.tsx", { platform: "windows", width: 1280, height: 800, locale });
    if (locale === "en-US") {
      await app.press("id:brand-menu");
      await app.press("id:brand-language");
      await app.press("id:brand-language-en-US");
      await app.waitFor("id:open-folders", { state: "gone" });
    }
    const client = app.layout("id:search-window")!;
    await app.rightClick("id:column-modified");
    await app.waitFor("id:context-menu-item-0");
    const panel = app.layout("role:menu")!;
    const scale = app.window("main").state()!.scaleFactor;
    expect(Math.round((client.x + client.width - panel.x - panel.width) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
    panelWidths.push(panel.width);
    await app.keyboard.press("Escape");
    await app.waitFor("id:context-menu-item-0", { state: "gone" });
  }
  expect(panelWidths[1]).toBeGreaterThan(panelWidths[0]);
});

test("brand zoom presets and keyboard steps share the same scale", async () => {
  const app = await open("../../App.tsx", options);
  await app.waitFor("id:search-input");
  const normal = app.layout("id:search-input")!.height;
  await app.press("id:brand-menu");
  await app.press("id:brand-zoom");
  expect(app.accessibility("id:brand-zoom-standard")?.checked).toBe("true");
  await app.press("id:brand-zoom-compact");
  await app.waitFor("id:brand-zoom", { state: "gone" });
  expect(app.layout("id:search-input")!.height).toBeLessThan(normal);
  await app.keyboard.press("ctrl+=");
  expect(app.layout("id:search-input")!.height).toBe(normal);
  await app.keyboard.press("ctrl+=");
  await app.press("id:brand-menu");
  await app.press("id:brand-zoom");
  expect(app.accessibility("id:brand-zoom-relaxed")?.checked).toBe("true");
  await app.press("id:brand-zoom-standard");
  expect(app.layout("id:search-input")!.height).toBe(normal);
});

test("the service switches load in the brand menu and clearing can be cancelled from the keyboard", async () => {
  const app = await open("../../App.tsx", options);
  await app.waitFor("id:search-input");
  await app.keyboard.press("ctrl+,");
  await app.press("id:brand-index");
  await app.waitUntil(() => app.accessibility("id:index-content")?.disabled === false);
  expect(app.accessibility("id:index-property")?.role).toBe("menuitemcheckbox");
  await app.press("id:index-clear");
  await app.waitFor("id:confirmation");
  expect(app.shows("text:清空内容索引？")).toBe(true);
  await app.keyboard.press("Escape");
  await app.waitFor("id:confirmation", { state: "gone" });
  await app.keyboard.press("Space");
  await app.waitFor("id:brand-index");
});

test("closing a management dialog restores the menu that launched it", async () => {
  const app = await open("../../App.tsx", options);
  for (const [trigger, item, field] of [
    ["scope-select", "scope-manage", "folder-path"],
    ["brand-menu", "open-folders", "folder-path"],
    ["brand-menu", "open-journal", "journal-filter"],
  ]) {
    await app.press("id:" + trigger);
    await app.press("id:" + item);
    await app.waitFor("id:" + field);
    await app.keyboard.press("Escape");
    await app.waitFor("id:" + field, { state: "gone" });
    await app.keyboard.press("Space");
    await app.waitFor("id:" + item);
    await app.keyboard.press("Escape");
    await app.waitFor("id:" + item, { state: "gone" });
  }
});

test("the brand menu opens about without checking and Escape restores the search window", async () => {
  const app = await open("../../App.tsx", options);
  await app.press("id:brand-menu");
  await app.press("id:open-about");
  await app.waitFor("id:about-version");
  expect(app.shows("id:update-check")).toBe(true);
  expect(app.shows("id:update-status")).toBe(false);
  await app.hover("id:update-check");
  await app.waitFor("text:检查更新");
  await app.hover("id:about-project");
  await app.waitFor("text:打开项目主页");
  await app.hover("id:about-version");
  await app.keyboard.press("escape");
  await app.waitFor("id:about", { state: "gone" });
  await app.keyboard.press("ctrl+t");
  await app.waitFor("id:search-tab-2");
});
