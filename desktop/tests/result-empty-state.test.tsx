import { expect, open, test } from "nsh/test";

for (const [category, query, message] of [
  ["all", "", "The index is empty. Check whether the scan has finished"],
  ["bin", "   ", "The Recycle Bin is empty"],
  ["bin", "report", "No matches. Clear the search to see all items"],
]) test("empty results distinguish " + message, async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800,
    host: { params: { empty: true, category, query } } });
  await app.waitFor(message);
  expect(app.accessibility("id:empty-results")!.name).toBe(message);
  expect(app.layout("id:result-row-0")).toBeNull();
});

test("result notice replaces stale rows and recovers through the inline action", async () => {
  const app = await open("./result-name-hints.tsx", { platform: "windows", width: 1280, height: 800, clock: {},
    host: { params: { recovery: true, content: true } } });
  await app.waitFor("无法连接后台服务");
  expect(app.layout("id:result-row-0")).toBeNull();
  const body = app.layout("id:empty-results")!;
  const art = app.layout("id:empty-illustration")!;
  const checkLayout = () => {
    const message = app.layout("id:empty-message")!;
    const action = app.layout("id:result-retry")!;
    expect(Math.abs((art.y + action.y + action.height) / 2 - body.y - body.height / 2)).toBeLessThan(1);
    expect(Math.abs((message.x + action.x + action.width) / 2 - body.x - body.width / 2)).toBeLessThan(1);
    expect(action.x).toBeGreaterThan(message.x + message.width);
    expect(Math.abs(message.y + message.height / 2 - action.y - action.height / 2)).toBeLessThan(1);
  };
  checkLayout();
  expect(app.accessibility("id:result-retry")!.name).toBe("重新连接");
  await app.hover("id:result-retry");
  await app.clock!.runFor(600);
  await app.waitFor("text:重新连接");
  await app.press("id:result-retry");
  await app.waitFor("无法读取内容搜索状态");
  checkLayout();
  expect(app.accessibility("id:result-retry")!.name).toBe("刷新");
  await app.press("id:result-retry");
  await app.waitFor("id:result-row-0");
  expect(app.layout("id:empty-results")).toBeNull();
});
