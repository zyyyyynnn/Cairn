import { bounds, figure } from "./figure.mjs";

const { layer, frame, stroke, screws, top, side, front, insignia, render } = figure([
  ...bounds({ x: -3, y: -3, w: 222, d: 128 }, -7, 131),
  ...bounds({ x: 8, y: 116, w: 96, d: 111 }, 70, 119),
], { azimuth: 54, elevation: 33 });

function cabinet() {
  const part = layer("base");
  const cover = layer("housing");
  for (const x of [4, 189]) for (const y of [4, 97]) {
    part("pad " + x + "," + y, x, y, -6, 23, 21, 12, 6, { finish: "steel" });
    part("foot " + x + "," + y, x - 1, y - 1, 6, 25, 23, 4, 6);
  }
  part("plinth", -2, -2, 10, 220, 126, 6, 4, { bevel: 1.2, tone: "hi" });
  part("back", 0, 0, 16, 216, 6, 104, 1);
  part("left", 0, 6, 16, 7, 116, 104, 1);
  cover("post", 105, 6, 16, 6, 116, 104, 1);
  const cheek = side(216);
  let panel = insignia(side(216), 77, 98, -30, -30) + frame(cheek, 9, 22, 107, 92, 4, "mid")
    + frame(cheek, 12, 25, 101, 86, 3)
    + screws(cheek, [18, 107], [31, 105]);
  for (const z of [43, 51, 59]) {
    panel += frame(cheek, 28, z, 65, 3, 1.5, "mid");
    panel += stroke(cheek, 29.5, z + 1, 91.5, z + 1, "mid");
  }
  cover("right", 209, 6, 16, 7, 116, 104, 1, { inner: panel, tone: "hi" });
  part("left shelf", 7, 6, 65, 98, 116, 5, 0.8);
  cover("right shelf", 111, 6, 65, 98, 116, 5, 0.8);
  cover("trim", 0, 0, 120, 216, 122, 3, 3, { finish: "steel" });
  cover("lid", -3, -3, 123, 222, 128, 7, 5, {
    tone: "hi", bevel: 1.4,
    inner: frame(top(130), 3, 3, 210, 116, 5) + screws(top(130), [10, 206], [10, 112]),
  });
}

function drawer(x, z, open) {
  const part = layer(open ? "fascia" : x === 8 ? "base" : "housing");
  const name = (open ? "open" : "closed") + " " + x + "," + z + " ";
  const y = open ? 214 : 122;
  if (!open) part(name + "box", x + 2, 10, z, 92, 106, 43, 1);
  part(name + "face", x, y - 6, z, 96, 6, 49, 1.8, {
    lit: open, tone: open ? "lit" : "hi", bevel: 0.8,
    inner: frame(front(y), x + 4, z + 3.5, 88, 42, 3),
  });
  part(name + "holder", x + 20, y, z + 24, 56, 2, 16, 0.8, {
    finish: "steel", inner: screws(front(y + 2), [x + 25, x + 71], [z + 32]),
  });
  const paper = front(y + 2.6);
  part(name + "label", x + 30, y + 2, z + 26, 36, 0.6, 12, 0.2, {
    finish: "paper",
    inner: open ? "" : stroke(paper, x + 34, z + 34, x + 54, z + 34, "mid", true)
      + stroke(paper, x + 34, z + 30, x + (x < 100 ? 59 : 48), z + 30, "lo", true),
  });
  for (const dx of [29, 61]) {
    part(name + "mount " + dx, x + dx - 1, y, z + 8, 8, 2, 10, 0.8, { finish: "steel" });
    part(name + "neck " + dx, x + dx, y + 2, z + 11, 6, 6, 5, 1);
  }
  part(name + "pull", x + 28, y + 8, z + 10, 40, 5, 7, 2, { tone: "hi", bevel: 1 });
}

function tray() {
  const part = layer("tray");
  const card = layer("card");
  part("floor", 11, 92, 70, 90, 116, 5, 1, {
    inner: frame(top(75), 19, 100, 74, 104, 3)
      + frame(top(75), 52, 103, 8, 99, 3, "mid"), finish: "steel",
  });
  part("stop", 15, 92, 75, 82, 4, 33, 1);
  for (const x of [11, 97]) {
    const rail = x === 11 ? part : layer("fascia");
    rail("wall " + x, x, 92, 75, 4, 116, 33, 1, { bevel: 0.7, tone: "hi" });
    rail("runner " + x, x === 11 ? 8 : 101, 103, 79, 3, 105, 9, 0.8, {
      inner: screws(side(x === 11 ? 11 : 104), [133, 201], [83.5]), finish: "steel",
    });
  }
  part("guide", 20, 127, 75, 72, 3, 12, 0.8, { finish: "steel" });
  card("follower", 16, 130, 75, 80, 3, 29, 1, {
    inner: frame(front(133), 24, 80, 64, 19, 4),
  });
  card("catch", 48, 129, 104, 16, 5, 5, 1);
}

function cards() {
  const part = layer("housing");
  part("back card", 62, 28, 130, 100, 60, 1.6, 3, { finish: "paper" });
  const page = top(133.2);
  const ink = stroke(page, 65, 47, 99, 47, "mid", true)
    + stroke(page, 65, 61, 142, 61, "lo", true)
    + stroke(page, 65, 71, 131, 71, "lo", true)
    + stroke(page, 65, 81, 106, 81, "lo", true);
  part("index card", 54, 34, 131.6, 100, 60, 1.6, 3, { finish: "paper", inner: ink, tone: "hi" });
}

cabinet();
tray();
drawer(8, 16, false);
drawer(112, 16, false);
drawer(112, 70, false);
drawer(8, 70, true);
cards();
render("catalog", "索引柜", [108, 61, 152, 92], {
  layers: ["base", "tray", "card", "fascia", "housing"],
});
