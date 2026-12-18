import { expect, open, test } from "nsh/test";

test("IME composition suspends global shortcuts and commits or cancels the query", async () => {
  const app = await open("./ime-composition.tsx", { platform: "windows", width: 500, height: 300 });
  await app.waitFor("id:ime-input");
  await app.compose("id:ime-input", "Cairn");
  await app.waitFor("text:mode:composing");
  expect(app.shows("text:value:<empty>")).toBe(true);
  await app.keyboard.press("ctrl+t");
  expect(app.shows("text:tabs:0")).toBe(true);
  await app.keyboard.press("Enter");
  await app.waitFor("text:value:Cairn");
  await app.waitFor("text:mode:query");
  await app.keyboard.press("ctrl+t");
  await app.waitFor("text:tabs:1");
  await app.compose("id:ime-input", "husky");
  await app.waitFor("text:mode:composing");
  await app.keyboard.press("Escape");
  await app.waitFor("text:mode:query");
  expect(app.shows("text:value:Cairn")).toBe(true);
  await app.keyboard.press("ctrl+t");
  await app.waitFor("text:tabs:2");
});
