import { host } from "nsh";
import { Window } from "nsh/desktop";
import "../App";

host.on("restore", () => {
  const window = Window.get("main")!;
  window.show();
  window.focus();
});
