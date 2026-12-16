import { open } from "nsh/test";

export const aboutWindow = { width: 1280, height: 800, platform: "windows" } as const;
export const offer = { version: [2, 1, 0].join("."), size: "26.0 MB" };
export const transitions = [["check", "download"], ["download", "install"]] as const;

export async function openInstantUpdate(first: "check" | "download") {
  const app = await open("./about.tsx", { ...aboutWindow, host: {}, clock: {} });
  const available = { outcome: "available", ...offer };
  await app.host.send("instant", first === "check"
    ? { result: available }
    : { initial: available, result: { outcome: "ready", ...offer } });
  await app.waitFor("id:update-" + first);
  return app;
}
