import { expect, open, test } from "nsh/test";

test("a long source path fits the scope menu and keeps its full accessible name", async () => {
  const app = await open("./source-scope.tsx", { platform: "windows", width: 900, height: 600 });
  const source = "role:menuitemradio[C:\\" + "department\\".repeat(20) + "Documents]";
  await app.press("id:scope-select");
  await app.waitFor(source);
  expect(app.texts().includes("All locations")).toBe(true);
  expect(app.texts().includes("Manage folder sources")).toBe(true);
  const row = app.layout(source)!;
  expect(row.width).toBeLessThanOrEqual(438);
  expect(row.width).toBeGreaterThan(300);
  await app.press(source);
  await app.press("id:scope-select");
  expect(app.accessibility(source)?.checked).toBe("true");
});
