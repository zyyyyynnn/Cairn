import { expect, open, test } from "nsh/test";

const results = (category: "all" | "bin", filename = "fictional-report.txt") => open("./result-name-hints.tsx", {
  platform: "windows", width: 1280, height: 800, host: { params: { category, filename } },
});

test("F2 selects the stem and a rejected name stays editable", async () => {
  const app = await results("all", "𐐀.归档.txt");
  await app.press("id:result-row-0");
  await app.keyboard.press("F2");
  await app.waitFor("id:rename-result");
  await app.type("id:rename-result", "CON");
  expect(app.value("id:rename-result")).toBe("CON.txt");
  await app.keyboard.press("Enter");
  await app.waitFor("Windows reserves this name. Choose a different name.");
  expect(app.shows("id:toast-rename-1")).toBe(true);
  expect(app.accessibility("id:toast-rename-1")?.role).toBe("alert");
  expect(app.shows("id:toast-action-rename-1")).toBe(false);
  expect(app.enabled("id:rename-result")).toBe(true);
  expect(app.value("id:rename-result")).toBe("CON.txt");
  await app.keyboard.press("Escape");
  await app.waitFor("id:rename-result", { state: "gone" });
  await app.waitFor("id:toast-rename-1", { state: "gone" });
});

test("whole bin commands ask about all items and allow cancellation", async () => {
  const app = await results("bin");
  for (const [action, description, confirm] of [
    ["Restore all items", "All items will return to their original locations.", "Restore all"],
    ["Empty Recycle Bin", "This permanently deletes everything in the Recycle Bin. You can't undo this.", "Empty bin"],
  ]) {
    await app.rightClick("id:result-row-0");
    await app.press("role:menuitem[" + action + "]");
    await app.waitFor(description);
    expect(app.texts().includes(confirm)).toBe(true);
    await app.press("id:confirm-cancel");
    await app.waitFor("id:confirmation", { state: "gone" });
    await app.waitFor("applied=0");
  }
});

test("row context menu shows the shortcut beside each bound command", async () => {
  const app = await results("all");
  await app.rightClick("id:result-row-0");
  await app.waitFor("text:F2");
  for (const label of ["Enter", "Del", "Ctrl+Enter", "Alt+Enter", "Ctrl+C", "Ctrl+Shift+N"]) {
    expect(app.shows("text:" + label)).toBe(true);
  }
});
