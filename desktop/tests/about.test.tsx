import { expect, open, test } from "nsh/test";

const aboutWindow = { width: 1280, height: 800, platform: "windows" } as const;
const offer = { version: [2, 1, 0].join("."), size: "26.0 MB" };
const transitions = [["check", "download"], ["download", "install"]] as const;

async function openInstantUpdate(first: "check" | "download") {
  const app = await open("./about.tsx", { ...aboutWindow, host: {}, clock: {} });
  const available = { outcome: "available", ...offer };
  await app.host.send("instant", first === "check"
    ? { result: available }
    : { initial: available, result: { outcome: "ready", ...offer } });
  await app.waitFor("id:update-" + first);
  return app;
}

const fixture = (language = "zh-CN") => open("./about.tsx", {
  ...aboutWindow, host: { params: { language } },
});

for (const [first, second] of transitions) {
  test("a double-click on " + first + " cannot trigger " + second, async () => {
    const app = await openInstantUpdate(first);
    const bounds = app.layout("id:update-" + first)!;
    await app.clock!.pause();
    await app.press("id:update-" + first);
    await app.press("id:update-" + second);
    expect(app.layout("id:update-" + second)).toEqual(bounds);
    expect(app.texts()).toContain(first);
    await app.clock!.runFor(600);
    await app.press("id:update-" + second);
    expect(app.texts()).toContain(first + " → " + second);
  });
}

test("a background download keeps its ring, version and action position through reopening", async () => {
  const app = await fixture();
  const backdrop = () => app.press("id:panel-backdrop", { position: { x: 16, y: 16 } });
  await app.waitFor("id:update-check");
  const panel = app.layout("id:about")!;
  const check = app.layout("id:update-check")!;
  await app.keyboard.press("enter");
  await app.waitFor("正在检查更新");
  expect(app.layout("id:about")!.height).toBe(panel.height);
  expect(app.shows("id:update-check")).toBe(false);
  await app.host.send("result", { outcome: "available", ...offer });
  await app.waitFor("id:update-download");
  expect(app.layout("id:update-download")).toEqual(check);
  const detail = app.layout("id:update-detail")!;
  await app.waitFor("text:" + offer.size);
  const size = app.layout("id:update-note")!;
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  expect(app.accessibility("id:update-progress")?.role).toBe("progressbar");
  expect(app.shows("id:update-download")).toBe(false);
  expect(app.layout("id:update-progress")).toEqual(check);
  expect(app.layout("id:update-detail")).toEqual(detail);
  expect(app.layout("id:update-note")).toEqual(size);
  await app.host.send("progress", { received: "13.0 MB", fraction: 0.5 });
  await app.hover("id:update-progress");
  await app.waitFor("text:50% · 13.0 MB");
  const hint = app.layout("text:50% · 13.0 MB")!;
  expect(hint.y + hint.height).toBeLessThan(check.y);
  expect(hint.y).toBeGreaterThan(panel.y);
  expect(Math.abs(hint.x + hint.width / 2 - (check.x + check.width / 2))).toBeLessThanOrEqual(1);
  await app.host.send("progress", { received: "15.6 MB", fraction: 0.6 });
  expect(app.texts()).toContain("60% · 15.6 MB");
  expect(app.accessibility("id:update-progress")?.value).toBe("60% · 15.6 MB / 26.0 MB");
  await backdrop();
  await app.waitFor("id:about", { state: "gone" });
  await app.host.send("progress", { received: "19.5 MB", fraction: 0.75 });
  await app.press("id:reopen");
  await app.waitFor("id:update-progress");
  expect(app.accessibility("id:update-progress")?.value).toBe("75% · 19.5 MB / 26.0 MB");
  expect(app.layout("id:update-progress")).toEqual(check);
  await app.host.send("result", { outcome: "ready", ...offer });
  await app.waitFor("id:update-install");
  await app.waitFor("text:已就绪");
  const ready = app.layout("id:update-note")!;
  expect([ready.x, ready.y]).toEqual([size.x, size.y]);
  expect(app.layout("id:update-detail")).toEqual(detail);
  expect(app.layout("id:update-install")).toEqual(check);
  expect(app.shows("id:update-progress")).toBe(false);
  expect(app.accessibility("id:update-install")?.name).toBe("重启并安装");
  await app.keyboard.press("escape");
  await app.waitFor("id:about", { state: "gone" });
  await app.press("id:reopen");
  await app.press("id:update-install");
  await backdrop();
  await app.keyboard.press("escape");
  await app.waitFor("正在启动安装程序");
  await app.host.send("result", { outcome: "cancelled", ...offer });
  await app.waitFor("已取消安装");
  await app.keyboard.press("escape");
  await app.waitFor("id:about", { state: "gone" });
  await app.waitFor("check → download → install");
  await app.press("id:reopen");
  await app.press("id:update-install");
  await app.host.send("result", { outcome: "launched" });
  await app.waitFor("id:about", { state: "gone" });
  await app.waitFor("check → download → install → install → quit");
});

test("a download with an unknown total reports received bytes once, inline", async () => {
  const app = await open("./about.tsx", { ...aboutWindow, host: { params: { language: "en-US" } }, clock: {} });
  await app.waitFor("id:update-check");
  await app.keyboard.press("enter");
  await app.host.send("result", { outcome: "available", version: offer.version });
  await app.waitFor("id:update-detail");
  const version = app.texts();
  await app.hover("id:update-detail");
  await app.clock!.runFor(700);
  expect(app.texts()).toEqual(version);
  await app.press("id:update-download");
  await app.host.send("progress", { received: "4.2 MB" });
  await app.waitFor("Downloading · 4.2 MB");
  expect(app.accessibility("id:update-progress")?.value).toBe("4.2 MB");
  const downloading = app.texts();
  await app.hover("id:update-progress");
  await app.clock!.runFor(700);
  expect(app.texts()).toEqual(downloading);
  await app.host.send("result", { outcome: "downloadFailed", version: offer.version });
  await app.waitFor("id:update-download");
  expect(app.shows("id:update-progress")).toBe(false);
});

test("a long release preserves the installed version and exposes the full tag and size by keyboard", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:about-version");
  const installed = app.accessibility("id:about-version")!.name;
  const width = app.layout("id:about-version")!.width;
  const version = [2026, 12, 12].join(".") + "-rc.18+windows.12";
  await app.press("id:update-check");
  await app.host.send("result", { outcome: "available", version, size: "106.4 MB" });
  await app.waitFor("id:update-detail");
  expect(app.layout("id:update-status")!.width).toBe(width);
  expect(app.shows("id:update-note")).toBe(false);
  expect(app.texts()).toContain(version);
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  expect(app.accessibility("id:update-status")?.name).toBe(installed + " · Update available · " + version + " · 106.4 MB");
  const hint = "text:" + version + " · 106.4 MB";
  await app.waitFor(hint);
  const panel = app.layout("id:about")!;
  const line = app.layout("id:version-line")!;
  const summary = app.layout(hint)!;
  expect(summary.y).toBeGreaterThan(line.y + line.height);
  expect(Math.abs(summary.x + summary.width / 2 - (line.x + line.width / 2))).toBeLessThanOrEqual(1);
  expect(summary.width).toBeLessThan(panel.width);
  expect(summary.clipped).toBe(false);
});

test("update failures keep the correct recovery action and never launch an unverified installer", async () => {
  const app = await fixture("en-US");
  const choose = async (action: string, name: string) => {
    const id = "id:update-" + action;
    expect(app.accessibility(id)?.name).toBe(name);
    await app.hover("id:about-icon");
    await app.hover(id);
    await app.waitFor("text:" + name);
    await app.press(id);
  };
  await app.waitFor("id:update-check");
  await app.keyboard.press("enter");
  await app.host.send("result", { outcome: "checkFailed" });
  await app.waitFor("label:Check again");
  await app.hover("id:update-status");
  await app.waitFor("text:Check your connection, then try again.");
  await choose("check", "Check again");
  await app.host.send("result", { outcome: "available", ...offer });
  await app.waitFor("id:update-download");
  const download = app.layout("id:update-download")!;
  await choose("download", "Download update");
  await app.host.send("result", { outcome: "verifyFailed", ...offer });
  await app.waitFor("Verification failed");
  expect(app.shows("id:update-install")).toBe(false);
  await choose("download", "Download update");
  await app.host.send("result", { outcome: "ready", ...offer });
  await app.waitFor("id:update-install");
  await app.waitFor("text:Ready");
  const install = app.layout("id:update-install")!;
  const project = app.layout("id:about-project")!;
  expect(project.x + project.width + 4).toBeLessThan(install.x);
  expect(install).toEqual(download);
  await choose("install", "Restart to install");
  await app.host.send("result", { outcome: "installFailed", ...offer });
  await app.waitFor("Installer failed to start");
  expect(app.shows("id:update-download")).toBe(true);
  expect(app.shows("id:update-install")).toBe(false);
});
