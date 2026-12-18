import { expect, test } from "nsh/test";
import { openApp } from "./harness";

test("brand menu layout, dialogs, index switches, about, and language switching", async () => {
  const app = await openApp();
  await app.press("id:brand-menu");
  await app.waitFor("id:open-folders");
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
  await app.keyboard.press("Escape");
  await app.waitFor("id:open-folders", { state: "gone" });

  for (const [trigger, item, field] of [
    ["scope-select", "scope-manage", "folder-path"],
    ["brand-menu", "open-folders", "folder-path"],
    ["brand-menu", "open-journal", "journal-filter"],
  ]) {
    await app.press("id:" + trigger);
    await app.press("id:" + item);
    await app.waitFor("id:" + field);
    if (field === "journal-filter") {
      await app.type("id:journal-filter", "cairn-journal-no-match-a28f3b");
      await app.waitFor("id:journal-empty");
      expect(app.layout("id:journal-empty")!.x).toBe(app.layout("id:journal-filter")!.x);
    }
    await app.keyboard.press("Escape");
    await app.waitFor("id:" + field, { state: "gone" });
    await app.keyboard.press("Space");
    await app.waitFor("id:" + item);
    await app.keyboard.press("Escape");
    await app.waitFor("id:" + item, { state: "gone" });
  }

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

  await app.press("id:brand-menu");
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

test("preferences, close action, language, and columns survive a new window", async () => {
  const first = await openApp();
  await first.press("id:brand-menu");
  await first.waitFor("id:brand-close");
  expect(first.shows("id:brand-autostart")).toBe(false);
  await first.press("id:brand-close");
  expect(first.accessibility("id:brand-close-tray")?.checked).toBe("true");
  await first.press("id:brand-close-exit");
  await first.waitFor("id:brand-close", { state: "gone" });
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

  const reopened = await openApp({ storage: first.storage() });
  await reopened.waitFor("id:sort-size-asc");
  expect(reopened.layout("id:column-path")!.x).toBe(position);
  await reopened.press("id:brand-menu");
  await reopened.press("id:brand-close");
  expect(reopened.accessibility("id:brand-close-exit")?.checked).toBe("true");
  await reopened.keyboard.press("Escape");
  await reopened.press("id:brand-exclude-ignore");
  await reopened.waitFor("id:brand-ignoreWhitespace");
  expect(reopened.accessibility("id:brand-ignoreWhitespace")?.checked).toBe("true");
  await reopened.keyboard.press("Escape");
  await reopened.waitFor("id:brand-ignoreWhitespace", { state: "gone" });
  await reopened.press("id:brand-language");
  expect(reopened.accessibility("id:brand-language-en-US")?.checked).toBe("true");
});

test("context menus follow pointer and stay within client margins", async () => {
  const app = await openApp({ clock: {} });
  await app.waitFor("id:result-row-0");
  const client = app.layout("id:search-window")!;
  const scale = app.window("main").state()!.scaleFactor;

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
  const rowPanel = app.layout("role:menu")!;
  expect(Math.round((client.y + client.height - rowPanel.y - rowPanel.height) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  expect(firstItem.y).toBeLessThan(bottomRow.y + bottomRow.height);
  await app.keyboard.press("Escape");
  await app.waitFor("打开所在文件夹", { state: "gone" });

  await app.rightClick("id:column-modified");
  await app.waitFor("反向排序");
  const zhPanel = app.layout("role:menu")!;
  expect(app.layout("id:context-menu-item-0")!.x + app.layout("id:context-menu-item-0")!.width).toBeLessThanOrEqual(client.x + client.width - 8);
  expect(Math.round((client.x + client.width - zhPanel.x - zhPanel.width) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  expect(Math.round((zhPanel.x - client.x) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  await app.keyboard.press("Escape");
  await app.waitFor("反向排序", { state: "gone" });

  const clock = app.clock!;
  clock.pause();
  await app.press("id:sidebar-toggle");
  await clock.runFor(200);
  await app.waitUntil(() => (app.layout("id:sidebar-seat")?.width ?? 0) < 1);
  expect(app.layout("id:results-table")!.x).toBeLessThanOrEqual(8);
  await nearPointer("size");

  await app.press("id:brand-menu");
  await app.press("id:brand-language");
  await app.press("id:brand-language-en-US");
  await app.waitFor("id:open-folders", { state: "gone" });
  await app.rightClick("id:column-modified");
  await app.waitFor("id:context-menu-item-0");
  const enPanel = app.layout("role:menu")!;
  expect(Math.round((client.x + client.width - enPanel.x - enPanel.width) * scale)).toBeGreaterThanOrEqual(Math.ceil(8 * scale));
  expect(enPanel.width).toBeGreaterThan(zhPanel.width);
  await app.keyboard.press("Escape");
  await app.waitFor("id:context-menu-item-0", { state: "gone" });
});
