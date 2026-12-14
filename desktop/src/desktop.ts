import { cleanup, effect, signal, untracked } from "nsh";
import { Application, currentWindow } from "nsh/desktop";
import { DesktopShell, type DesktopCommand, type Launch } from "cairn-native";
import type { WindowPreferences } from "./preferences";

type WindowActions = {
  modal: () => boolean;
  launch: (plan: Launch) => void;
  search: () => void;
  settings: () => void;
  journal: () => void;
  updateLabel: () => string;
  update: () => void;
  hotkeyUnavailable: () => void;
};

type Request = DesktopCommand | Launch;

export function createDesktop(settings: WindowPreferences) {
  const startup = DesktopShell.launch();
  const opening = signal<Launch | null>(startup.hidden ? null : startup);
  const updateLabel = signal("tray_check_updates");
  const pending: Request[] = [];
  let deliver: ((request: Request) => void) | undefined;
  function dispatch(request: Request) {
    if (request === "exit") { Application.quit(); return; }
    if (deliver) { deliver(request); return; }
    if (!opening() && typeof request === "object") {
      opening.set(request);
      return;
    }
    pending.push(request === "toggle" ? "search" : request);
    if (request !== "hotkeyUnavailable" && !opening()) opening.set(startup);
  }
  cleanup(Application.on("secondInstance", ({ args }) => {
    const plan = DesktopShell.launch(args);
    if (!plan.hidden) dispatch(plan);
  }));
  DesktopShell.registerHotkey(dispatch);
  effect(() => {
    if (!settings.ready()) return;
    void DesktopShell.installTray(settings.locale(), updateLabel(), dispatch)
      .catch(reason => { settings.error.set(String(reason)); if (!opening()) opening.set(startup); });
  });
  function attach(actions: WindowActions) {
    const handle = bindWindow(settings, actions);
    effect(() => updateLabel.set(actions.updateLabel()));
    effect(() => {
      deliver = handle;
      untracked(() => pending.splice(0).forEach(handle));
      cleanup(() => { deliver = undefined; });
    });
  }
  return { opening, attach };
}

function bindWindow(settings: WindowPreferences, actions: WindowActions) {
  const win = currentWindow();
  cleanup(win.on("closePress", () => {
    if (settings.closeAction() === "tray") win.hide();
    else Application.quit();
  }));
  const launches = signal<Launch[]>([]);
  effect(() => {
    const [next, ...rest] = launches();
    if (!next || actions.modal()) return;
    untracked(() => { actions.launch(next); launches.set(rest); });
  });
  return (command: Request) => {
    if (command === "hotkeyUnavailable") { actions.hotkeyUnavailable(); return; }
    const state = win.state();
    if (command === "toggle" && state?.visible && state.focused) { win.hide(); return; }
    if (state?.minimized) win.restore();
    if (!state?.visible) win.show();
    win.focus();
    if (typeof command === "object") {
      launches.update(items => [...items, command]);
      return;
    }
    if (actions.modal()) return;
    switch (command) {
      case "toggle":
      case "search": actions.search(); break;
      case "settings": actions.settings(); break;
      case "journal": actions.journal(); break;
      case "update": actions.update(); break;
      case "theme": {
        const scheme = settings.scheme();
        void settings.setScheme(scheme === "system" ? "light" : scheme === "light" ? "dark" : "system");
        break;
      }
      case "language": {
        const language = settings.language();
        void settings.setLanguage(language === "system" ? "zh-CN" : language === "zh-CN" ? "en-US" : "system");
        break;
      }
      case "closeAction": void settings.setCloseAction(settings.closeAction() === "tray" ? "exit" : "tray"); break;
    }
  };
}
