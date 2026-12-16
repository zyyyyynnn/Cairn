import { expect, test } from "nsh/test";
import { openInstantUpdate, transitions } from "./about-fixture";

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
