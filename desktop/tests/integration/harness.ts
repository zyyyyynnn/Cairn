import { open, type OpenOptions } from "nsh/test";

const defaultModules = {
  "cairn-native": {
    "Locale.system": "zh-CN",
    "DesktopShell.registerHotkey": () => {},
    "DesktopShell.installTray": () => {},
    "Shell.open": async () => {},
    "Shell.reveal": async () => {},
    "Shell.properties": async () => {},
    "Shell.rename": async () => true,
    "Shell.trash": async () => true,
    "Shell.copyText": () => {},
    "Shell.pickFolder": async () => null,
  },
};

export function openApp(overrides: OpenOptions = {}) {
  const nativeOverrides = overrides.modules?.["cairn-native"] ?? {};
  return open("../../App.tsx", {
    platform: "windows",
    width: 1280,
    height: 800,
    locale: "zh-CN",
    ...overrides,
    modules: {
      ...overrides.modules,
      "cairn-native": { ...defaultModules["cairn-native"], ...nativeOverrides },
    },
  });
}
