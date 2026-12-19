import { expect, test } from "nsh/test";
import cairn from "../../themes/cairn";

test("cairn floating surfaces are opaque popovers without material in both appearances", () => {
  for (const name of ["overlay", "modal", "hint"] as const) {
    for (const mode of ["light", "dark"] as const) {
      expect(cairn.spec.surfaces[name][mode]?.material).toBeNull();
      expect(cairn.spec.surfaces[name][mode]?.background).toBe("popover");
    }
  }
});
