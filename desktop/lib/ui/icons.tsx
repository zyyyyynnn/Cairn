// Built-in UI icon paths derived from lucide (ISC). See NOTICE.

import { Canvas, Image, Path2D, Text } from "nsh";

import { terminal } from "./theme";
import { joinClass, lookClasses, tintClass } from "./look";

export type IconNode = readonly (readonly [
  tag: string,
  attrs: Record<string, string | number | undefined>,
])[];

export type IconSource = IconNode | string;

export const ArrowLeft: IconNode = [
  ["path", { d: "m12 19-7-7 7-7" }],
  ["path", { d: "M19 12H5" }],
];

export const ArrowRight: IconNode = [
  ["path", { d: "M5 12h14" }],
  ["path", { d: "m12 5 7 7-7 7" }],
];

export const Check: IconNode = [["path", { d: "M20 6 9 17l-5-5" }]];

export const ChevronLeft: IconNode = [["path", { d: "m15 18-6-6 6-6" }]];

export const ChevronRight: IconNode = [["path", { d: "m9 18 6-6-6-6" }]];

const ICON_BOX = 24;

const ICON_WEIGHT = 2;

type IconElement = IconNode[number];

type IconPathOf<P> = (d: string) => P;

interface IconCanvas<P> {
  beginPath(): void;
  moveTo(x: number, y: number): void;
  lineTo(x: number, y: number): void;
  closePath(): void;
  arc(x: number, y: number, radius: number, start: number, end: number): void;
  ellipse(
    x: number,
    y: number,
    radiusX: number,
    radiusY: number,
    rotation: number,
    start: number,
    end: number,
  ): void;
  roundRect(x: number, y: number, w: number, h: number, radius?: number): void;
  stroke(path?: P): void;
  fill(path?: P): void;
}

const TURN = Math.PI * 2;

const SHAPES: ReadonlySet<string> = new Set(["circle", "ellipse", "rect", "line"]);

const attrNumber = (attrs: IconElement[1], name: string, fallback = 0) => {
  const value = attrs[name];
  return value == null ? fallback : Number(value);
};

const coordinates = (attrs: IconElement[1]) => {
  const value = String(attrs.points ?? "").trim();
  return value === "" ? [] : value.split(/[\s,]+/).map(Number);
};

function drawElement<P>(
  tag: string,
  attrs: IconElement[1],
  canvas: IconCanvas<P>,
  options: { fill: boolean; path: IconPathOf<P> },
) {
  const paint = () => (options.fill ? canvas.fill() : canvas.stroke());

  if (tag === "path") {
    const d = String(attrs.d ?? "");
    if (d === "") return;
    const drawn = options.path(d);
    if (options.fill) canvas.fill(drawn);
    else canvas.stroke(drawn);
    return;
  }

  if (tag === "polyline" || tag === "polygon") {
    const points = coordinates(attrs);
    if (points.length < 4) return;
    canvas.beginPath();
    canvas.moveTo(points[0], points[1]);
    for (let i = 2; i + 1 < points.length; i += 2) canvas.lineTo(points[i], points[i + 1]);
    if (tag === "polygon") canvas.closePath();
    paint();
    return;
  }

  if (!SHAPES.has(tag)) return;
  canvas.beginPath();
  switch (tag) {
    case "circle":
      canvas.arc(attrNumber(attrs, "cx"), attrNumber(attrs, "cy"), attrNumber(attrs, "r"), 0, TURN);
      break;
    case "ellipse":
      canvas.ellipse(
        attrNumber(attrs, "cx"),
        attrNumber(attrs, "cy"),
        attrNumber(attrs, "rx"),
        attrNumber(attrs, "ry"),
        0,
        0,
        TURN,
      );
      break;
    case "rect":
      canvas.roundRect(
        attrNumber(attrs, "x"),
        attrNumber(attrs, "y"),
        attrNumber(attrs, "width"),
        attrNumber(attrs, "height"),
        attrNumber(attrs, "rx", attrNumber(attrs, "ry")),
      );
      break;
    case "line":
      canvas.moveTo(attrNumber(attrs, "x1"), attrNumber(attrs, "y1"));
      canvas.lineTo(attrNumber(attrs, "x2"), attrNumber(attrs, "y2"));
      break;
  }
  paint();
}

export function drawIcon<P>(
  icon: IconNode,
  canvas: IconCanvas<P>,
  options: { fill?: boolean; path: IconPathOf<P> },
): void {
  const fill = options.fill === true;
  for (const [tag, attrs] of icon) drawElement(tag, attrs, canvas, { fill, path: options.path });
}

function svgElement(tag: string, attrs: IconNode[number][1]) {
  const written = Object.entries(attrs)
    .filter(([, value]) => value != null)
    .map(([name, value]) => `${name}="${String(value)}"`)
    .join(" ");
  return `<${tag} ${written}/>`;
}

type IconImageOptions = {
  weight?: number;
  ink?: string;
};

export function iconImage(icon: IconNode, options: IconImageOptions = {}): string {
  const stroke = options.ink ?? "currentColor";
  const weight = options.weight ?? ICON_WEIGHT;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${ICON_BOX}" height="${ICON_BOX}" viewBox="0 0 ${ICON_BOX} ${ICON_BOX}" fill="none" stroke="${stroke}" stroke-width="${weight}" stroke-linecap="round" stroke-linejoin="round">${icon.map(([tag, attrs]) => svgElement(tag, attrs)).join("")}</svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

const parsed = new Map<string, Path2D>();

function pathOf(d: string) {
  let path = parsed.get(d);
  if (!path) {
    path = new Path2D(d);
    parsed.set(d, path);
  }
  return path;
}

const directional: ReadonlySet<IconNode> = new Set<IconNode>([
  ChevronRight,
  ChevronLeft,
  ArrowLeft,
  ArrowRight,
]);

export type IconProps = {
  icon: IconSource;
  size?: number;
  tint: string;
  weight?: number;
  fill?: boolean;
  class?: string;
};

export function Icon(props: IconProps) {
  return (
    <If
      when={terminal && props.icon === Check}
      else={
        <If
          when={typeof props.icon === "string"}
          else={
            <Canvas
              class={directional.has(props.icon as IconNode) ? "rtl:-scale-x-100" : undefined}
              style={{ pointerEvents: "none", width: props.size ?? 20, height: props.size ?? 20 }}
              draw={(cx, { width }) => {
                cx.scale(width / ICON_BOX, width / ICON_BOX);
                cx.strokeStyle = props.tint;
                cx.fillStyle = props.tint;
                cx.lineWidth = props.weight ?? ICON_WEIGHT;
                cx.lineCap = "round";
                cx.lineJoin = "round";
                drawIcon(props.icon as IconNode, cx as IconCanvas<Path2D>, {
                  fill: props.fill,
                  path: pathOf,
                });
              }}
            />
          }
        >
          <If when={!terminal}>
            <Image
              src={props.icon as string}
              class={joinClass(
                lookClasses({ tintColor: props.tint }).class,
                tintClass(props.class),
              )}
              style={{
                pointerEvents: "none",
                width: props.size ?? 20,
                height: props.size ?? 20,
              }}
            />
          </If>
        </If>
      }
    >
      <Text style={{ color: props.tint }}>✓</Text>
    </If>
  );
}

export function IconLabel(props: { label: string } & Omit<IconProps, "fill">) {
  return terminal ? (
    <Text style={{ color: props.tint }}>{props.label}</Text>
  ) : (
    <Icon
      icon={props.icon}
      size={props.size}
      tint={props.tint}
      weight={props.weight}
      class={props.class}
    />
  );
}

const TEMPLATE_INK = "#000"; // color: template ink a drawing is recoloured from, never painted

export function CheckMark(props: { size?: number; tint: string; weight?: number }) {
  return (
    <Image
      src={iconImage(Check, { weight: props.weight ?? ICON_WEIGHT, ink: TEMPLATE_INK })}
      style={{
        pointerEvents: "none",
        width: props.size ?? 20,
        height: props.size ?? 20,
        tintColor: props.tint,
      }}
    />
  );
}
