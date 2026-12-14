import { expect, test } from "nsh/test";
import cairn from "../themes/cairn";

test("cairn overlay surface is an opaque popover without material in both appearances", () => {
  const overlay = cairn.spec.surfaces.overlay as unknown as Record<"light" | "dark", Record<string, unknown>>;
  for (const mode of ["light", "dark"] as const) {
    expect(overlay[mode].material).toBeNull();
    const background = overlay[mode].background as { alpha?: number } | string;
    expect(typeof background === "string" || background.alpha === undefined).toBe(true);
  }
});

test("cairn hint surface is an opaque popover without material in both appearances", () => {
  const hint = cairn.spec.surfaces.hint as unknown as Record<"light" | "dark", Record<string, unknown>>;
  for (const mode of ["light", "dark"] as const) {
    expect(hint[mode].material).toBeNull();
    expect(hint[mode].background).toBe("popover");
  }
});
