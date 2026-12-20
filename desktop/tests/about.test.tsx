import { expect, open, test } from "nsh/test";

const aboutWindow = { width: 1280, height: 800, platform: "windows" } as const;
const offer = { version: [2, 1, 0].join("."), size: "26.0 MB" };
const pkg = { version: offer.version, build: 2, size: 27262976 };
const appOffer = { version: offer.version, url: "https://example.invalid/CairnSetup.exe", canInstall: false, shell: false };

const fixture = (language = "zh-CN") => open("./about.tsx", {
  ...aboutWindow, host: { params: { language } }, clock: {},
});

const logText = (instance: Awaited<ReturnType<typeof fixture>>) => instance.texts().join(" ");
const count = (text: string, needle: string) => text.split(needle).length - 1;
// Closely spaced presses count as one double-click and are ignored by the panel; advance the virtual clock between actions.
const settle = async (instance: Awaited<ReturnType<typeof fixture>>) => instance.clock!.runFor(700);

async function checkPackages(appInstance: Awaited<ReturnType<typeof fixture>>) {
  await appInstance.waitFor("id:update-check");
  await appInstance.press("id:update-check");
  await appInstance.host.send("pkg", pkg);
  await appInstance.waitFor("id:update-download");
}

test("a double-click on check cannot start a second check", async () => {
  const app = await fixture();
  await app.waitFor("id:update-check");
  const check = app.layout("id:update-check")!;
  await app.press("id:update-check");
  await app.keyboard.press("enter");
  await app.keyboard.press("enter");
  expect(app.shows("id:update-check")).toBe(false);
  await app.host.send("pkg", pkg);
  await app.waitFor("id:update-download");
  expect(app.layout("id:update-download")).toEqual(check);
  expect(count(logText(app), "checkPackage")).toBe(1);
});

test("a double-click cannot trigger the next update action", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  await app.host.send("pkg", pkg);
  const check = app.layout("id:update-check")!;
  await app.press("id:update-check");
  await app.waitFor("id:update-download");
  expect(app.layout("id:update-download")).toEqual(check);
  await app.press("id:update-download");
  expect(app.shows("id:update-download")).toBe(true);
  expect(logText(app)).not.toContain("downloadPackage");
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  expect(count(logText(app), "downloadPackage")).toBe(1);
});

test("a double-click on download cannot start the installer", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  await app.host.send("pkg", null);
  await app.host.send("app", appOffer);
  await app.press("id:update-check");
  await app.waitFor("id:update-download");
  await settle(app);
  await app.press("id:update-download");
  await app.host.send("result", { outcome: "ready", ...offer });
  await app.waitFor("id:update-install");
  await app.press("id:update-install");
  expect(app.shows("id:update-install")).toBe(true);
  expect(logText(app)).not.toContain("installApp");
  await settle(app);
  await app.press("id:update-install");
  await app.host.send("result", { outcome: "launched" });
  await app.waitFor("id:about", { state: "gone" });
  expect(count(logText(app), "installApp")).toBe(1);
});

test("a package is offered before a full app and restarts into the package", async () => {
  const app = await fixture();
  await checkPackages(app);
  await app.host.send("app", appOffer);
  await settle(app);
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  await app.keyboard.press("enter");
  await app.host.send("result", {});
  await app.waitFor("id:update-restart");
  await settle(app);
  await app.press("id:update-restart");
  await app.keyboard.press("enter");
  await app.host.send("result", {});
  await app.waitFor("id:update-restart", { state: "gone" });
  const log = logText(app);
  expect(log).toContain("downloadPackage");
  expect(log).toContain("quit");
  expect(count(log, "downloadPackage")).toBe(1);
  expect(count(log, "restart")).toBe(1);
  expect(log).not.toContain("checkApp");
});

test("a package this host cannot run falls back to the full app", async () => {
  const app = await fixture();
  await app.waitFor("id:update-check");
  await app.press("id:update-check");
  await app.host.send("pkg", null);
  await app.host.send("app", appOffer);
  await app.waitFor("id:update-download");
  expect(logText(app)).toContain("checkPackage → checkApp");
  await settle(app);
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  await app.keyboard.press("enter");
  await app.host.send("result", { outcome: "ready", ...offer });
  await app.waitFor("id:update-install");
  await settle(app);
  await app.press("id:update-install");
  await app.keyboard.press("enter");
  await app.host.send("result", { outcome: "launched" });
  await app.waitFor("id:update-install", { state: "gone" });
  const log = logText(app);
  expect(log).toContain("downloadApp");
  expect(log).toContain("installApp → quit");
  expect(count(log, "downloadApp")).toBe(1);
  expect(count(log, "installApp")).toBe(1);
});

test("a manifest with a bad signature is refused at check time", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  await app.keyboard.press("enter");
  await app.host.send("fail", "update manifest: signature does not verify");
  await app.waitFor("label:Check again");
  await app.hover("id:update-status");
  await app.waitFor("text:Check your connection, then try again.");
  expect(app.shows("id:update-download")).toBe(false);
});

test("a refused package is verified against the trusted roots and never runs", async () => {
  const app = await fixture("en-US");
  await checkPackages(app);
  await settle(app);
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  await app.host.send("fail", "package refused: signed by key `x`, which is not trusted");
  await app.waitFor("text:Verification failed");
  expect(app.shows("id:update-restart")).toBe(false);
  await app.waitFor("id:update-download");
});

test("a background download keeps its ring, version and action position through reopening", async () => {
  const app = await fixture();
  const backdrop = () => app.press("id:panel-backdrop", { position: { x: 16, y: 16 } });
  await app.waitFor("id:update-check");
  const panel = app.layout("id:about")!;
  const check = app.layout("id:update-check")!;
  await app.keyboard.press("enter");
  await app.waitFor("text:" + "正在检查更新");
  expect(app.layout("id:about")!.height).toBe(panel.height);
  expect(app.shows("id:update-check")).toBe(false);
  await app.host.send("pkg", null);
  await app.host.send("app", appOffer);
  await app.waitFor("id:update-download");
  expect(app.layout("id:update-download")).toEqual(check);
  const detail = app.layout("id:update-detail")!;
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  expect(app.accessibility("id:update-progress")?.role).toBe("progressbar");
  expect(app.shows("id:update-download")).toBe(false);
  expect(app.layout("id:update-progress")).toEqual(check);
  await app.host.send("progress", { received: "13.0 MB", total: "26.0 MB", fraction: 0.5 });
  await app.hover("id:update-progress");
  await app.waitFor("text:50% · 13.0 MB");
  const hint = app.layout("text:50% · 13.0 MB")!;
  expect(hint.y + hint.height).toBeLessThan(check.y);
  expect(hint.y).toBeGreaterThan(panel.y);
  expect(Math.abs(hint.x + hint.width / 2 - (check.x + check.width / 2))).toBeLessThanOrEqual(1);
  await app.host.send("progress", { received: "15.6 MB", total: "26.0 MB", fraction: 0.6 });
  expect(app.texts()).toContain("60% · 15.6 MB");
  expect(app.accessibility("id:update-progress")?.value).toBe("60% · 15.6 MB / 26.0 MB");
  await backdrop();
  await app.waitFor("id:about", { state: "gone" });
  await app.host.send("progress", { received: "19.5 MB", total: "26.0 MB", fraction: 0.75 });
  await app.press("id:reopen");
  await app.waitFor("id:update-progress");
  expect(app.accessibility("id:update-progress")?.value).toBe("75% · 19.5 MB / 26.0 MB");
  expect(app.layout("id:update-progress")).toEqual(check);
  expect(app.layout("id:update-detail")?.width).toBe(detail.width);
  await app.host.send("result", { outcome: "ready", ...offer });
  await app.waitFor("id:update-install");
  await app.waitFor("text:已就绪");
  expect(app.layout("id:update-detail")).toEqual(detail);
  expect(app.shows("id:update-progress")).toBe(false);
  expect(app.layout("id:update-install")).toEqual(check);
  expect(app.accessibility("id:update-install")?.name).toBe("重启并安装");
  await app.keyboard.press("escape");
  await app.waitFor("id:about", { state: "gone" });
  await app.press("id:reopen");
  await settle(app);
  await app.press("id:update-install");
  await backdrop();
  await app.keyboard.press("escape");
  await app.waitFor("text:" + "正在启动安装程序");
  await app.host.send("result", { outcome: "cancelled", ...offer });
  await app.waitFor("text:" + "已取消安装");
  await app.keyboard.press("escape");
  await app.waitFor("id:about", { state: "gone" });
  await app.press("id:reopen");
  await settle(app);
  await app.press("id:update-install");
  await app.host.send("result", { outcome: "launched" });
  await app.waitFor("id:about", { state: "gone" });
  const log = logText(app);
  expect(log).toContain("checkPackage → checkApp");
  expect(log).toContain("downloadApp");
  expect(count(log, "installApp")).toBe(2);
  expect(count(log, "quit")).toBe(1);
});

test("a download with an unknown total reports received bytes once, inline", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  await app.keyboard.press("enter");
  await app.host.send("pkg", { version: offer.version, build: 2 });
  await app.waitFor("id:update-detail");
  const version = app.texts();
  await app.hover("id:update-detail");
  await app.clock!.runFor(700);
  expect(app.texts()).toEqual(version);
  await app.press("id:update-download");
  await app.host.send("progress", { received: 4404019, total: null });
  await app.waitFor("Downloading · 4.2 MB");
  expect(app.accessibility("id:update-progress")?.value).toBe("4.2 MB");
  const downloading = app.texts();
  await app.hover("id:update-progress");
  await app.clock!.runFor(700);
  expect(app.texts()).toEqual(downloading);
  await app.host.send("fail", "update download: connection closed");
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
  await app.host.send("pkg", { version, build: 2, size: 27262976 });
  await app.waitFor("id:update-detail");
  expect(app.layout("id:update-status")!.width).toBe(width);
  expect(app.texts()).toContain(version);
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  expect(app.accessibility("id:update-status")?.name).toBe(installed + " · Update available · " + version + " · 26.0 MB");
  const hint = "text:" + version + " · 26.0 MB";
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
    await settle(app);
    await app.press(id);
  };
  await app.waitFor("id:update-check");
  await app.keyboard.press("enter");
  await app.host.send("fail", "network unreachable");
  await app.waitFor("label:Check again");
  await app.hover("id:update-status");
  await app.waitFor("text:Check your connection, then try again.");
  await choose("check", "Check again");
  await app.host.send("pkg", null);
  await app.host.send("app", appOffer);
  await app.waitFor("id:update-download");
  const download = app.layout("id:update-download")!;
  await choose("download", "Download update");
  await app.host.send("result", { outcome: "verifyFailed", ...offer });
  await app.waitFor("text:Verification failed");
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
  await app.waitFor("text:Installer failed to start");
  expect(app.shows("id:update-download")).toBe(true);
  expect(app.shows("id:update-install")).toBe(false);
});

test("the startup report names the version just installed", async () => {
  const app = await fixture();
  await app.host.send("initial", { outcome: "updated", version: offer.version });
  await app.waitFor("text:finished:updated");
  await app.waitFor("id:update-check");
});

test("the update slot stays fixed while checking and reports the up-to-date state", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  const slot = app.layout("id:update-slot")!;
  const check = app.layout("id:update-check")!;
  await app.keyboard.press("enter");
  await app.waitFor("id:update-busy");
  expect(app.layout("id:update-slot")).toEqual(slot);
  expect(app.layout("id:update-busy")).toEqual(check);
  expect(app.accessibility("id:update-busy")?.name).toBe("Checking for updates");
  expect(app.accessibility("id:update-busy")?.busy).toBe(true);
  await app.host.send("pkg", null);
  await app.host.send("app", null);
  await app.waitFor("id:update-check");
  await app.waitFor("text:Cairn is up to date");
  expect(app.layout("id:update-slot")).toEqual(slot);
  expect(app.layout("id:update-check")).toEqual(check);
});

test("package download shows progress inline", async () => {
  const app = await fixture("en-US");
  await checkPackages(app);
  const detail = app.layout("id:update-detail")!;
  const note = app.layout("id:update-note")!;
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  await app.host.send("progress", { received: 13631488, total: null });
  await app.waitFor("text:Downloading");
  await app.waitFor("text:50%");
  expect(app.accessibility("id:update-progress")?.role).toBe("progressbar");
  expect(app.accessibility("id:update-progress")?.value).toBe("50% · 13.0 MB / 26.0 MB");
  await app.host.send("result", {});
  await app.waitFor("id:update-restart");
  await app.waitFor("text:Ready");
  const ready = app.layout("id:update-note")!;
  expect([ready.x, ready.y]).toEqual([note.x, note.y]);
  expect(app.layout("id:update-detail")).toEqual(detail);
  expect(app.shows("id:update-progress")).toBe(false);
});

test("a package without an offered size shows percent when the callback reports the total", async () => {
  const app = await fixture("en-US");
  await app.waitFor("id:update-check");
  await app.press("id:update-check");
  await app.host.send("pkg", { version: offer.version, build: 2 });
  await app.waitFor("id:update-download");
  await settle(app);
  await app.press("id:update-download");
  await app.waitFor("id:update-progress");
  await app.host.send("progress", { received: 13631488, total: 27262976 });
  await app.waitFor("text:50%");
  expect(app.accessibility("id:update-progress")?.value).toBe("50% · 13.0 MB / 26.0 MB");
  expect(app.layout("id:update-detail")).toBeTruthy();
});
