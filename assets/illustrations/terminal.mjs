import { bounds, figure, mark } from "./figure.mjs";

const { part, top, side, front, frame, stroke, screws, insignia, render } = figure([
  ...bounds({ x: 0, y: 0, w: 200, d: 123 }, -6, 151),
  ...bounds({ x: 2, y: 123, w: 196, d: 77 }, -6, 29),
], { azimuth: 57, elevation: 26 });

for (const x of [6, 170]) for (const y of [6, 169]) {
  part("foot " + x + "," + y, x, y, -6, 24, 22, 10, 4, { finish: "steel" });
}
part("plinth", 1, 0, 4, 198, 200, 8, 5, { bevel: 1.5, tone: "hi" });
part("chassis", 0, 0, 12, 200, 123, 22, 5, {
  inner: screws(side(200), [10, 113], [23]) + frame(side(200), 21, 19, 81, 8, 3),
});
part("keyboard surround", 2, 123, 12, 196, 76, 9, 5, {
  bevel: 1.2, tone: "hi", inner: frame(top(21), 8, 128, 184, 65, 4, "mid"),
});
part("key bed", 10, 130, 21, 180, 61, 1, 3, { finish: "steel" });
const keys = [
  [1,1,1,1,1,1,1,1,1,1,2],
  [1.5,1,1,1,1,1,1,1,1,1.5,1],
  [2,1,1,1,1,1,1,1,1,2],
  [1,1,1,5,1,1,2],
];
for (const [row, widths] of keys.entries()) {
  let x = 13;
  for (const [column, units] of widths.entries()) {
    const w = units * 14.6 - 2;
    const y = 132 + row * 14.8;
    const name = row === 2 && column === widths.length - 1 ? "return" : "key " + row + "," + column;
    part(name, x, y, 22, w, 12.5, 6, 2, {
      bevel: 1.2, finish: units > 1 && units < 5 ? "steel" : "paper",
    });
    x += units * 14.6;
  }
}

const cheek = side(200);
let vents = frame(cheek, 10, 43, 76, 99, 6, "mid")
  + screws(cheek, [17, 79], [50, 135])
  + insignia(cheek, 63, 88, -30, -30);
for (let z = 97; z < 126; z += 6) vents += frame(cheek, 21, z, 54, 2.6, 1.3, "mid");
let grille = frame(top(151), 12, 9, 176, 75, 6) + screws(top(151), [19, 181], [16, 77]);
for (let x = 47; x < 154; x += 8) grille += frame(top(151), x, 25, 3, 43, 1.5, "mid");
part("monitor", 0, 0, 34, 200, 94, 117, 7, { tone: "hi", inner: vents + grille, bevel: 2 });
part("gasket", 2, 94, 35, 196, 3, 115, 1, { finish: "steel" });
part("fascia", 0, 97, 34, 200, 22, 117, 5, {
  bevel: 2, tone: "hi", inner: frame(front(119), 8, 40, 184, 105, 7)
    + frame(front(119), 160, 93, 23, 38, 2.5)
    + screws(front(119), [155, 186], [45, 140]),
});
part("bezel", 20, 119, 53, 127, 3, 79, 1, { finish: "steel", tone: "hi" });
const glass = front(123);
const display = frame(glass, 28, 60, 111, 65, 8);
const cross = mark(glass, "M66 75L101 110 M66 110L101 75", 7);
part("display", 24, 122, 56, 119, 1, 73, 0.5, { lit: true, tone: "hi", inner: display });
for (const z of [54, 74]) {
  part("switch " + z, 164, 119, z, 15, 5, 12, 2, {
    inner: stroke(front(124), 164, z + 8, 179, z + 8, "mid"),
  });
}
for (const z of [101, 110, 119]) {
  part("indicator " + z, 166, 119, z, 11, 2, 4, 1, {
    finish: "steel", inner: z === 119 ? mark(front(121), "M166 119H177V123H166Z") : "",
  });
}
render("terminal", "故障终端", [100, 100, 140, 130], { part: "return", emblem: cross });
