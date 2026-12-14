import { readFileSync, writeFileSync } from "node:fs";
import * as k from "../../.agents/skills/anatomy/kit/iso-kit.mjs";
import * as audit from "../../.agents/skills/anatomy/kit/audit.mjs";

const width = 360, height = 288;
export const bounds = k.boxCorners;

function frame(plane, x, y, w, d, r, tone = "lo") {
  const outline = k.roundedPlan({ x, y, w, d, r }, 4).map(([u, v]) => plane(u, v));
  return k.lineSvg(k.pathOf(outline, true), { tone });
}

function stroke(plane, u, v, x, y, tone, free = false) {
  return k.lineSvg(k.pathOf([plane(u, v), plane(x, y)]), { tone, free });
}

function screws(plane, xs, ys) {
  let detail = "";
  for (const x of xs) for (const y of ys) {
    detail += frame(plane, x - 1.9, y - 1.9, 3.8, 3.8, 1.9, "mid");
    detail += stroke(plane, x - 1.35, y + 1.35, x + 1.35, y - 1.35, "mid");
  }
  return detail;
}

function onPlane(plane, x, y, w, h) {
  const [a, b] = plane(x, y);
  const [c, d] = plane(x + w, y);
  const [e, f] = plane(x, y + h);
  return 'matrix(' + [c - a, d - b, e - a, f - b, a, b].map(v => +v.toFixed(5)).join(" ") + ')';
}

function insignia(plane, x, y, w, h) {
  const mark = readFileSync(new URL("../icons/cairn-mark.svg", import.meta.url), "utf8");
  const face = onPlane(plane, x, y, w, h);
  return '<g class="stamp" transform="' + face + ' scale(0.0009765625)">'
    + mark.match(/<ellipse [^>]+\/>/g).join("") + '</g>';
}

export function figure(points, angles) {
  const camera = k.fitProjection(points, width, height, { pad: 10, ...angles });
  const scene = audit.recorder(camera);
  const project = (x, y, z) => k.iso([x, y, z], camera);
  const top = z => (x, y) => project(x, y, z);
  const front = y => (x, z) => project(x, y, z);
  const side = x => (y, z) => project(x, y, z);

  function part(name, x, y, z, w, d, h, r, { tone = "mid", inner, bevel = 0, finish, lit } = {}) {
    const plan = { x, y, w, d, r };
    const paths = k.slabOf(plan, z, h, camera, 4, bevel);
    const shape = audit.slab(plan, z, h, { name, ground: z === -6 }, 4);
    return scene.put({
      name, at: [x + w / 2, y + d / 2, z + h / 2],
      shapes: [scene.solid(shape)],
      svg: k.solidSvg(paths, { tone, inner, lit, crease: "lo", className: finish }),
    });
  }

  const layer = id => (...args) => { part(...args).layer = id; };

  function render(name, label, [x, y, rx, ry], motion) {
    audit.settle(scene, camera);
    audit.auditOrExit(scene, camera);
    const base = onPlane(top(-6), x, y, 1, 1);
    const shadow = '<defs><radialGradient id="contact"><stop stop-opacity=".2"/>'
      + '<stop offset=".68" stop-opacity=".11"/><stop offset="1" stop-opacity="0"/></radialGradient></defs>'
      + '<ellipse transform="' + base + '" rx="' + rx + '" ry="' + ry + '" fill="url(#contact)"/>';
    const items = scene.items.sort((a, b) => a.key - b.key);
    const paint = parts => parts.map(item => item.svg).join("\n");
    let layers;
    if (motion.layers) {
      const groups = Object.groupBy(items, item => item.layer);
      layers = Object.fromEntries(motion.layers.map(id => [id, paint(groups[id])]));
    } else {
      const take = part => {
        const index = items.findIndex(item => item.name === part);
        if (index < 0) throw new Error(`Missing moving part: ${part}`);
        return { index, svg: items.splice(index, 1)[0].svg };
      };
      const head = motion.carriage ? take(motion.carriage).svg : "";
      const { index, svg: moving } = take(motion.part);
      const fixed = motion.clamp
        ? `<defs><clipPath id="clamp"><path d="${k.pathOf(motion.clamp, true)}"/></clipPath></defs><g clip-path="url(#clamp)">${moving}</g>`
        : "";
      layers = {
        base: paint(items.slice(0, index)), moving,
        front: fixed + paint(items.slice(index)), carriage: head, emblem: motion.emblem,
      };
    }
    layers.base = shadow + layers.base;
    const drawing = Object.entries(layers).filter(([, body]) => body)
      .map(([id, body]) => `\n<g data-layer="${id}">${body}</g>`).join("");
    for (const theme of Object.keys(themes)) {
      const svg = k.figureSvg({ width, height, label, body: stylesheet(theme, symbolInks[name]) + drawing });
      writeFileSync(new URL(name + "-" + theme + ".svg", import.meta.url), svg + "\n");
    }
  }
  return { part, layer, top, front, side, render, frame, stroke, screws, insignia };
}

const symbolEdge = 0.85;

function stylesheet(theme, ink) {
  const [paper, top, s0, s1, s2, s3, lo, mid, hi, lit] = themes[theme];
  const edge = theme === "light" ? mid : "none";
  const symbols = ink ? [
    '.signal{fill:' + ink.rest + ';stroke:' + edge + ';stroke-width:' + symbolEdge + '}',
    '.symbol,.symbol-edge{fill:none;stroke-linecap:round;stroke-linejoin:round}',
    '.symbol-edge{stroke:' + edge + '}',
    '.symbol{stroke:' + ink.rest + '}',
    '.engaged .signal{fill:' + ink[theme] + '}',
    '.engaged .symbol{stroke:' + ink[theme] + '}',
  ] : [
    '.engaged .iso-line{stroke:' + hi + '}',
    '.engaged .iso-shade{fill:' + s1 + '}',
  ];
  return '<style>' + [
    ...symbols,
    '.stamp{fill:' + mid + '}',
    '.iso-fill{fill:' + paper + '}',
    '.iso-top,.paper .iso-shade{fill:' + top + '}',
    ...[s0,s1,s2,s3].map((color, i) => '.iso-shade[data-shade="' + i + '"]{fill:' + color + '}'),
    '.steel .iso-shade,.steel .iso-top{fill:' + s0 + '}',
    '.iso-solid[data-lit] .iso-shade{fill:' + paper + '}',
    '.iso-line{stroke-linecap:round;stroke-linejoin:round;fill:none;stroke-width:1;stroke:' + lo + '}',
    '.iso-line[data-tone="mid"]{stroke:' + mid + '}',
    '.iso-line[data-tone="hi"]{stroke:' + hi + ';stroke-width:1.25}',
    '.iso-line[data-tone="lit"]{stroke:' + lit + ';stroke-width:1.5}',
  ].join('\n') + '</style>';
}

const themes = {
  light: ["#fbfbfb","#ffffff","#d8d8d8","#e2e2e2","#eaeaea","#f1f1f1","#b4b4b4","#828282","#565656","#333333"],
  dark:  ["#434343","#393939","#282828","#2e2e2e","#303030","#323232","#636363","#949494","#bbbbbb","#e4e4e4"],
};

const symbolInks = {
  feeder: { rest: "#b8aa86", light: "#926c29", dark: "#eed397" },
  terminal: { rest: "#c6a290", light: "#aa5b39", dark: "#f1c1a9" },
};

export function mark(plane, path, weight) {
  const shape = `transform="${onPlane(plane, 0, 0, 1, 1)}" d="${path}"`;
  if (!weight) return `<path class="signal" ${shape}/>`;
  return `<path class="symbol-edge" stroke-width="${weight + 2 * symbolEdge}" ${shape}/>`
    + `<path class="symbol" stroke-width="${weight}" ${shape}/>`;
}
