import { cleanup, host, mount } from "nsh";
import { Setup, type SetupProgress, type SetupState } from "cairn-maintenance";
import { SetupWindow } from "../src/setup-window";

mount(() => {
  const setup = new Setup();
  cleanup(() => setup.dispose());
  const uninstall = host.params.uninstall === true;
  const initial = setup.state();
  let advance: ((value: SetupProgress) => void) | undefined;
  let complete: ((result: SetupState) => void) | undefined;
  host.on<number>("progress", percent => advance!({ caption: uninstall ? "uninstall_progress_working" : "progress_copying", percent }));
  host.on<boolean>("finish", success => complete!({
    ...initial, page: success ? uninstall ? "uninstalled" : "finished" : "failed",
    heading: setup.label(success ? uninstall ? "uninstall_done_title" : "finish_title" : "error_title"),
    description: setup.label(success ? uninstall ? "uninstall_done_body" : "finish_body" : "error_msi_busy"),
    hasLog: true, action: success ? uninstall ? null : "open" : "retry",
  }));
  return <SetupWindow client={{
    title: () => setup.title(), uninstall: () => uninstall,
    label: key => setup.label(key), percent: value => setup.percent(value),
    state: () => uninstall ? {
      ...initial, page: "uninstall", heading: setup.label("uninstall_title"),
      description: setup.label("uninstall_body"), action: "uninstall",
    } : initial,
    pathError: path => setup.pathError(path), browse: async () => null,
    log: async () => Array.from({ length: 200 }, (_, i) => "Event " + (i + 1)),
    openInstalled: () => { throw new Error("Launch rejected"); },
    submit: (_, publish) => new Promise(resolve => {
      advance = publish;
      complete = resolve;
    }),
  }} />;
});
