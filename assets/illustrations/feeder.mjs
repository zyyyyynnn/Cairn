import { bounds, figure, mark } from "./figure.mjs";

const { part, frame, top, front, side, screws, stroke, insignia, render } = figure([
  ...bounds({ x: 0, y: 0, w: 226, d: 143 }, -6, 82),
  ...bounds({ x: 29, y: 55, w: 146, d: 2 }, 82, 181),
  ...bounds({ x: 24, y: 143, w: 156, d: 65 }, 14, 23),
], { azimuth: 54, elevation: 27 });

for (const x of [6, 196]) for (const y of [6, 114]) {
  part("foot " + x + "," + y, x, y, -6, 23, 23, 12, 5, { finish: "steel" });
}
part("base", 0, 0, 6, 226, 143, 9, 6, { tone: "hi", bevel: 2 });
const cheek = side(225);
let panel = frame(cheek, 9, 21, 124, 40, 4, "mid")
  + screws(cheek, [16, 126], [28, 54]) + insignia(cheek, 110, 54, -26, -26);
for (let y = 28; y < 73; y += 6) panel += frame(cheek, y, 28, 2.5, 26, 1.2, "mid");
part("housing", 1, 1, 15, 224, 140, 51, 5, {
  tone: "hi", inner: panel + frame(front(141), 187, 21, 24, 39, 3)
    + screws(front(141), [9, 217], [24, 57]),
});
part("seam", 3, 3, 66, 220, 136, 3, 3, { finish: "steel" });
part("back cover", 0, 0, 69, 226, 50, 13, 5, {
  bevel: 2, tone: "hi", inner: screws(top(82), [11, 215], [10, 40])
    + frame(top(82), 23, 12, 179, 25, 4),
});
part("front cover", 0, 64, 69, 226, 79, 13, 5, {
  bevel: 2, tone: "hi", inner: frame(top(82), 9, 75, 167, 57, 4)
    + screws(top(82), [15, 170], [81, 126]),
});
part("roller", 14, 50, 69, 176, 14, 10, 2, { finish: "steel" });
for (const x of [0, 190]) {
  part("hinge " + x, x, 50, 69, x === 0 ? 14 : 36, 14, 13, 2);
}
for (const x of [18, 175]) {
  part("guide " + x, x, 50, 79, 11, 14, 13, 2, { bevel: 1 });
  part("latch " + x, x+2, 51, 92, 7, 12, 3, 1, { finish: "steel" });
}
const sheet = front(57);
let print = stroke(sheet, 41, 79, 41, 181, "lo") + stroke(sheet, 163, 79, 163, 181, "lo")
  + stroke(sheet, 48, 170, 91, 170, "mid", true)
  + stroke(sheet, 48, 165, 77, 165, "lo", true)
  + frame(sheet, 136, 164, 18, 8, 1.5, "mid");
for (let z = 90; z <= 174; z += 12) {
  for (const x of [33, 167]) print += frame(sheet, x, z, 4, 4, 2, "mid");
}
const warning = mark(sheet, "M102 157L136 103H68Z M102 136V121", 5.5)
  + mark(sheet, "M105 112a3 3 0 1 1-6 0a3 3 0 1 1 6 0Z");
part("form", 29, 55, 79, 146, 2, 102, 0.7, { lit: true, tone: "hi", inner: print });

const windowPane = top(83);
let mechanism = frame(windowPane, 26, 90, 133, 27, 4, "mid");
for (const y of [96, 110]) mechanism += stroke(windowPane, 26, y, 159, y, "mid");
for (let x = 31; x < 154; x += 7) {
  mechanism += stroke(windowPane, x, 90, x, x % 2 ? 94 : 92, "mid");
}
part("inspection window", 21, 85, 82, 143, 37, 1, 6, { inner: mechanism, finish: "steel" });
part("carriage", 62, 94, 83, 32, 18, 2, 2, {
  inner: frame(top(85), 66, 97, 24, 12, 2, "mid") + screws(top(85), [70,86], [103]),
});
part("keypad", 184, 74, 82, 32, 58, 2, 4, { finish: "steel" });
for (const y of [91, 104, 117]) part("button " + y, 189, y, 84, 22, 10, 4, 2, { bevel: 1 });
part("status", 191, 79, 84, 18, 5, 1, 1, {
  inner: mark(top(85), "M192 80H208V83H192Z"),
});
for (const z of [28, 34, 40, 46, 52]) {
  part("grip " + z, 192, 141, z, 14, 3, 2, 1, { finish: "steel" });
}

part("mouth", 19, 141, 18, 166, 3, 34, 1, {
  finish: "steel", inner: frame(front(144), 24, 24, 156, 21, 4, "hi"),
});
part("lip", 20, 144, 43, 164, 5, 8, 2, { bevel: 1, tone: "hi" });
for (let x = 28; x < 180; x += 12) part("tooth " + x, x, 144, 38, 4, 2, 5, 0.6);
part("tray", 24, 144, 15, 156, 64, 5, 4, { bevel: 1, tone: "hi" });
for (const x of [24, 175]) {
  part("rail " + x, x, 144, 20, 5, 60, 7, 1, { bevel: 1 });
}
const card = top(21);
let lines = stroke(card, 46, 144, 46, 201, "lo") + stroke(card, 158, 144, 158, 201, "lo");
for (const [i, w] of [91, 73, 87, 50].entries()) {
  const y = 161 + i * 9;
  lines += stroke(card, 55, y, 55+w, y, "lo", true);
}
part("output", 32, 144, 20, 140, 57, 1, 1, { finish: "paper", inner: lines });
render("feeder", "进纸警示", [113, 78, 146, 105], {
  part: "form", emblem: warning, carriage: "carriage",
  clamp: [sheet(26, 76), sheet(180, 76), sheet(180, 89.8), sheet(26, 89.8)],
});
