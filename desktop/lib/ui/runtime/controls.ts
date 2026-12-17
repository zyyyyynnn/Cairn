// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewStyle } from "nsh";

import type { ColorExpr, ControlsSpec, ModeOrFlat, SlotSize, TrackSpec } from "../schema";
import { colors, pairedInk, resolveColor, resolveTokenAliases, tints } from "./colors";
import { buttonCorner, resolveCorner, shape, snapStroke, stroke } from "./metrics";
import { activeSpec, cache, readMode, readTiered } from "./state";
import {
  compileSurfaceLayer,
  type EdgeSides,
  faceColor,
  mergeSurfaceSpec,
  optionalEdgeShadow,
  resolveEdge,
  resolveFaceExpr,
  resolveFill,
  resolveShadow,
  type ResolvedFace,
  type ResolvedSurface,
  surfaceShadow,
} from "./surfaces";

export interface ResolvedTrack {
  readonly face: string | null;
  readonly edge: string | null;
  readonly corner: number;
  readonly style: ViewStyle;
}

function resolveTrack(t: TrackSpec): ResolvedTrack {
  const face = faceColor(t.face);
  const edge = t.edge.color === "none" ? null : resolveColor(t.edge.color);
  const width = snapStroke(readTiered(t.edge.width));
  const shadow = t.shade === "none" ? undefined : surfaceShadow(t.shade);
  return {
    face,
    edge,
    corner: resolveCorner(t.corner),
    style: {
      ...(face === null ? {} : { backgroundColor: face }),
      ...(edge === null ? { borderWidth: 0 } : { borderWidth: width, borderColor: edge }),
      ...(shadow === undefined ? {} : { boxShadow: shadow }),
    },
  };
}

function resolveBoxSize(
  raw: SlotSize | { readonly pointer: SlotSize; readonly touch: SlotSize },
  fallback?: readonly [number, number],
): readonly [number, number] {
  const val = readTiered(raw);
  if (val === "same") {
    if (!fallback) throw new Error("`same` size requires a resting thumb size");
    return fallback;
  }
  return typeof val === "number" ? [val, val] : val;
}

function paintClass(
  color: ModeOrFlat<ColorExpr>,
  variant: "bg" | "border",
  state?: "focus" | "hover" | "selected",
): string {
  const resolved = resolveColor(color) ?? colors.primaryInk;
  return `${state ? `${state}:` : ""}${variant}-[color:${resolved.replace(/\s+/g, "_")}]`;
}

function edgeClass(color: string | null, side: "all" | "bottom"): string {
  if (color === null) return side === "bottom" ? "border-b-transparent" : "border-transparent";
  const utility = side === "bottom" ? "border-b" : "border";
  return `${utility}-[color:${color.replace(/\s+/g, "_")}]`;
}

export interface ResolvedEdge {
  readonly width: number;
  readonly color: string | null;
}

export interface ResolvedChoiceEdge extends ResolvedEdge {
  readonly disabledColor: string | null;
}

export interface ResolvedSwitchEdge {
  readonly off: number;
  readonly on: number;
  readonly color: string | null;
}

export function control<K extends keyof ResolvedControlMap>(name: K): ResolvedControlMap[K] {
  const m = cache();
  const cached = m.controls[name];
  if (cached !== undefined) return cached;
  const out = RESOLVERS[name](activeSpec().controls);
  m.controls[name] = out;
  return out;
}

type ResolverMap = {
  readonly [K in keyof ResolvedControlMap]: (controls: ControlsSpec) => ResolvedControlMap[K];
};

const RESOLVERS: ResolverMap = {
  button(c) {
    const b = c.button;
    const shadeStyle = b.shade === "none" ? "none" : (surfaceShadow(b.shade) ?? "none");
    const secFace = resolveFaceExpr(readMode(b.secondary.face));
    const secEdge = b.secondary.edge === "none" ? null : resolveEdge(b.secondary.edge);
    const outFace = resolveFaceExpr(readMode(b.outline.face));
    const outEdge = resolveEdge(b.outline.edge) ?? { borderColor: colors.border };
    const edgeStyle = (e: { borderColor: string } & EdgeSides): ViewStyle => ({ ...e });
    const pressFace = resolveFaceExpr(readMode(b.pressed.face));
    const tintFace = resolveFaceExpr(readMode(b.tint.face));
    const tintEdge = resolveColor(readMode(b.tint.edge)) ?? colors.primaryInk;
    const desEdge = b.destructive.edge === "none" ? null : resolveColor(b.destructive.edge);
    return {
      corner: buttonCorner,
      shadow: shadeStyle,
      pressed: {
        style: {
          borderColor: "transparent",
          boxShadow: "none",
          ...(pressFace?.style ?? {}),
        } satisfies ViewStyle,
        ink: resolveColor(b.pressed.ink) ?? colors.primaryForeground,
        face: pressFace,
      },
      tint: {
        style: {
          ...(tintFace?.style ?? {}),
          borderColor: tintEdge,
        } satisfies ViewStyle,
        face: tintFace,
        edge: tintEdge,
      },
      secondary: {
        style: {
          ...(secFace?.style ?? {}),
          ...(secEdge ? edgeStyle(secEdge) : { borderColor: "transparent" }),
          boxShadow: shadeStyle,
        } satisfies ViewStyle,
        face: secFace,
        ink: secFace?.ink ?? pairedInk(secFace?.color, "secondary") ?? colors.foreground,
      },
      outline: { face: outFace?.color ?? null, resolvedFace: outFace, edge: edgeStyle(outEdge) },
      outlineEdge: outEdge.borderColor,
      destructive: {
        edge: desEdge,
        style: {
          backgroundColor: tints.destructive,
          borderColor: desEdge ?? "transparent",
          ...(b.shade === "none" ? {} : { boxShadow: shadeStyle }),
        } satisfies ViewStyle,
        ink: colors.destructive,
      },
    };
  },
  badge(c) {
    const f = c.badge.field;
    return {
      corner: resolveCorner(c.badge.corner),
      field: {
        corner: resolveCorner(f.corner),
        face: resolveColor(f.face),
        edge: resolveColor(f.edge),
      },
    };
  },
  field(c) {
    const f = c.field;
    const edges = f.edge.sides ? ("all" as const) : ("bottom" as const);
    const sideColor = edges === "all" ? (resolveColor(f.edge.color) ?? colors.input) : null;
    const bottomColor = resolveColor(f.edge.bottom) ?? colors.input;
    return {
      trigger: f.trigger,
      edges,
      width: stroke.control,
      radius: shape.control,
      bottomRadius: edges === "bottom" ? 0 : shape.control,
      sideColor,
      sideClass: edgeClass(sideColor, "all"),
      bottomColor,
      bottomClass: edgeClass(bottomColor, "bottom"),
      face: resolveColor(f.face) ?? colors.card,
      hoverFace: resolveColor(f.hover.face),
      hoverEdge: resolveColor(f.hover.edge),
      focusFace: resolveColor(f.focus.face),
      shadow: f.shade === "none" ? "none" : (surfaceShadow(f.shade) ?? "none"),
      focusLine: f.focus.line,
      focusWidth: f.focus.width,
      focusRing: f.focus.shape === "ring",
    };
  },
  choice(c) {
    const ch = c.choice;
    const size = readTiered(ch.size);
    const box = readTiered(ch.box);
    const corner = resolveCorner(readTiered(ch.corner));
    const edgeColor = resolveColor(ch.edge.color);
    const disabledColor =
      ch.edge.disabled === undefined ? edgeColor : resolveColor(ch.edge.disabled);
    const checkedFace = resolveFaceExpr(ch.checked.face);
    const radioFace = resolveFaceExpr(ch.radio.checked.face);
    return {
      size,
      box,
      corner,
      cell: resolveCorner(ch.cell),
      face: faceColor(ch.face),
      shadow: ch.shade === "none" ? "none" : (surfaceShadow(ch.shade) ?? "none"),
      edge: {
        width: edgeColor === null ? 0 : snapStroke(readTiered(ch.edge.width)),
        color: edgeColor,
        disabledColor,
      },
      checkedStyle: checkedFace?.style ?? null,
      radioStyle: radioFace?.style ?? null,
    };
  },
  dot(c) {
    const dot = c.dot;
    const edgeColor = dot.edge === undefined ? null : resolveColor(dot.edge.color);
    const inset = readTiered(dot.inset);
    const hover = readTiered(dot.hover ?? dot.inset);
    const pressed = readTiered(dot.pressed ?? dot.inset);
    return {
      inset,
      hover,
      pressed,
      dot(container: number) {
        const size = (ring: number) => Math.max(0, container - 2 * ring);
        return { size: size(inset), hover: size(hover), pressed: size(pressed) };
      },
      edge:
        dot.edge === undefined || edgeColor === null
          ? null
          : { width: snapStroke(readTiered(dot.edge.width)), color: edgeColor },
      color: dot.color === undefined ? null : resolveColor(dot.color),
    };
  },
  switch(c) {
    const sw = c.switch;
    const size = readTiered(sw.size);
    const smallSize = readTiered(sw.small.size);
    const smallThumb = resolveBoxSize(sw.small.thumb);
    const thumb = resolveBoxSize(sw.thumb.size);
    const thumbOn = resolveBoxSize(sw.thumb.on, thumb);
    const thumbPress = resolveBoxSize(sw.thumb.press, thumb);
    const thumbHover = resolveBoxSize(sw.thumb.hover ?? "same", thumb);
    const shadow = resolveShadow(sw.thumb.shadow);
    const checkedFace = sw.thumb.checked?.face;
    const thumbFace = (checked: boolean) =>
      resolveFaceExpr(readMode(checked && checkedFace !== undefined ? checkedFace : sw.thumb.face));
    const buildThumbStyle = (checked: boolean): ViewStyle => {
      const face = thumbFace(checked);
      const bg = face?.color ?? null;
      const checkedEdge = sw.thumb.checked?.edge;
      const border = resolveColor(
        checked && checkedEdge !== undefined ? checkedEdge : sw.thumb.edge,
      );
      const checkedGrad = sw.thumb.checked?.gradient;
      const grad = checked && checkedGrad !== undefined ? checkedGrad : sw.thumb.gradient;
      const resolvedGrad = readMode(grad ?? null);
      return {
        ...(bg !== null ? { backgroundColor: bg } : {}),
        ...(border !== null ? { borderColor: border } : {}),
        backgroundImage: resolvedGrad ? resolveTokenAliases(resolvedGrad) : "none",
        ...(shadow !== undefined ? { boxShadow: shadow } : {}),
      };
    };
    const offFace = thumbFace(false);
    const onFace = thumbFace(true);
    const offStyle = buildThumbStyle(false);
    const onStyle = buildThumbStyle(true);
    return {
      width: size[0],
      height: size[1],
      smallWidth: smallSize[0],
      smallHeight: smallSize[1],
      trackOffFace: faceColor(sw.trackOffFace) ?? colors.muted,
      edge: {
        off: snapStroke(readTiered(sw.edge.off)),
        on: snapStroke(readTiered(sw.edge.on)),
        color: sw.edge.color === "none" ? null : resolveColor(sw.edge.color),
      },
      thumbWidth: thumb[0],
      thumbHeight: thumb[1],
      thumbSmallWidth: smallThumb[0],
      thumbSmallHeight: smallThumb[1],
      thumbOnWidth: thumbOn[0],
      thumbOnHeight: thumbOn[1],
      thumbPressWidth: thumbPress[0],
      thumbPressHeight: thumbPress[1],
      thumbHoverWidth: thumbHover[0],
      thumbHoverHeight: thumbHover[1],
      thumbPressOpacity: sw.thumb.pressOpacity ?? 1,
      thumbStyle: (checked: boolean): ViewStyle => (checked ? onStyle : offStyle),
      thumbFace: (checked: boolean): ResolvedFace | null => (checked ? onFace : offFace),
    };
  },
  track(c) {
    const r = c.track;
    const grooveColor = faceColor(r.face) ?? colors.muted;
    const shadeShadow = r.shade === "none" ? "none" : (surfaceShadow(r.shade) ?? "none");
    const edgeColor = r.edge.color === "none" ? null : resolveColor(r.edge.color);
    return {
      face: grooveColor,
      shadow: optionalEdgeShadow(
        edgeColor ?? undefined,
        typeof shadeShadow === "string" ? shadeShadow : undefined,
        readTiered(r.edge.width),
      ),
      hasShade: r.shade !== "none",
    };
  },
  fill(c) {
    return resolveFill(c.fill);
  },
  slider(c) {
    const sl = c.slider;
    const thumb = resolveBoxSize(sl.thumb.size);
    const dragging = resolveBoxSize(sl.thumb.dragging, thumb);
    const grad = readMode(sl.thumb.gradient ?? null);
    const edge = resolveColor(sl.thumb.edge);
    const shadow = resolveShadow(sl.thumb.shadow);
    const face = resolveFaceExpr(readMode(sl.thumb.face));
    const draggingFace =
      sl.thumb.draggingFace === undefined ? null : resolveFaceExpr(readMode(sl.thumb.draggingFace));
    return {
      height: readTiered(sl.height),
      band: readTiered(sl.band),
      thumbWidth: thumb[0],
      thumbHeight: thumb[1],
      thumbDraggingWidth: dragging[0],
      thumbDraggingHeight: dragging[1],
      thumbDraggingOpacity: sl.thumb.draggingOpacity ?? 1,
      thumbStyle: {
        backgroundColor: face?.color ?? colors.card,
        ...(grad ? { backgroundImage: resolveTokenAliases(grad) } : {}),
        borderColor: edge ?? "transparent",
        ...(shadow !== undefined ? { boxShadow: shadow } : {}),
      } satisfies ViewStyle,
      thumbFace: face,
      thumbDraggingFace: draggingFace?.color ?? null,
      hasThumbEdge: edge !== null && edge !== "transparent",
      thumbEdgeColor: edge,
      thumbShadow: shadow,
    };
  },
  progress(c) {
    return {
      height: c.progress.height,
      thinHeight: c.progress.thinHeight,
    };
  },
  scrollbar(c) {
    return { thickness: readTiered(c.scrollbar.thickness) };
  },
  splitter(c) {
    return { handleWidth: c.splitter.handleWidth };
  },
  chart(c) {
    return {
      markSize: c.chart.mark.size,
      markRing: c.chart.mark.ring,
      legendSize: c.chart.legend.size,
      legendCorner: resolveCorner(c.chart.legend.corner),
    };
  },
  spinner(c) {
    return { trackOpacity: c.spinner.trackOpacity };
  },
  popup(c) {
    return { corner: resolveCorner(c.popup.corner) };
  },
  list(c) {
    const highlight = c.list.item.highlight;
    const selected = c.list.item.selected;
    const bgCls = paintClass(highlight, "bg", "focus");
    const edge = c.list.item.edge;
    const edgeFill = edge === "none" ? null : paintClass(edge, "border");
    const edgeCls = edgeFill === null ? null : `focus:${edgeFill}`;
    const hover = resolveColor(c.list.item.hover) ?? colors.accent;
    const optionHighlight = c.list.option.highlight;
    const optionBgCls = paintClass(optionHighlight, "bg", "focus");
    const optionEdge = c.list.option.edge;
    const optionEdgeFill = optionEdge === "none" ? null : paintClass(optionEdge, "border");
    const optionEdgeCls = optionEdgeFill === null ? null : `focus:${optionEdgeFill}`;
    return {
      highlightClass: (withEdge = true) => (withEdge && edgeCls ? `${edgeCls} ` : "") + bgCls,
      selectedClass: paintClass(selected, "bg", "selected"),
      selectedFillClass: paintClass(selected, "bg"),
      fillClass: paintClass(highlight, "bg"),
      edgeClass: edgeFill,
      hoverClass: paintClass(c.list.item.hover, "bg", "hover"),
      hover,
      highlightInk: pairedInk(resolveColor(highlight), "accent") ?? colors.foreground,
      selectedInk: pairedInk(resolveColor(selected), "accent") ?? colors.foreground,
      option: {
        highlightClass: (withEdge = true) =>
          (withEdge && optionEdgeCls ? `${optionEdgeCls} ` : "") + optionBgCls,
        fillClass: paintClass(optionHighlight, "bg"),
        edgeClass: optionEdgeFill,
        highlightInk: pairedInk(resolveColor(optionHighlight), "accent") ?? colors.foreground,
      },
    };
  },
  tabs(c) {
    return {
      track: resolveTrack(c.tabs.track),
      indicator: compileSurfaceLayer(mergeSurfaceSpec(c.tabs.indicator)),
      selectedWeight:
        c.tabs.selectedWeight === undefined ? null : readTiered(c.tabs.selectedWeight),
    };
  },
  toolbar(c) {
    return { track: resolveTrack(c.toolbar.track) };
  },
  well(c) {
    return { edge: c.well.edge === "none" ? null : resolveColor(c.well.edge) };
  },
};

export interface ResolvedControlMap {
  button: {
    readonly corner: (size: "sm" | "default" | "lg") => number;
    readonly shadow: ViewStyle["boxShadow"];
    readonly pressed: {
      readonly style: ViewStyle;
      readonly ink: string;
      readonly face: ResolvedFace | null;
    };
    readonly tint: {
      readonly style: ViewStyle;
      readonly face: ResolvedFace | null;
      readonly edge: string;
    };
    readonly secondary: {
      readonly style: ViewStyle;
      readonly ink: string;
      readonly face: ResolvedFace | null;
    };
    readonly outline: {
      readonly face: string | null;
      readonly resolvedFace: ResolvedFace | null;
      readonly edge: ViewStyle;
    };
    readonly outlineEdge: string;
    readonly destructive: {
      readonly edge: string | null;
      readonly style: ViewStyle;
      readonly ink: string;
    };
  };
  badge: {
    readonly corner: number;
    readonly field: {
      readonly corner: number;
      readonly face: string | null;
      readonly edge: string | null;
    };
  };
  field: {
    readonly trigger: "field" | "button";
    readonly edges: "all" | "bottom";
    readonly width: number;
    readonly radius: number;
    readonly bottomRadius: number;
    readonly sideColor: string | null;
    readonly sideClass: string;
    readonly bottomColor: string;
    readonly bottomClass: string;
    readonly face: string;
    readonly hoverFace: string | null;
    readonly hoverEdge: string | null;
    readonly focusFace: string | null;
    readonly shadow: ViewStyle["boxShadow"];
    readonly focusLine: boolean;
    readonly focusWidth: number;
    readonly focusRing: boolean;
  };
  choice: {
    readonly size: number;
    readonly box: number;
    readonly corner: number;
    readonly cell: number;
    readonly face: string | null;
    readonly shadow: ViewStyle["boxShadow"];
    readonly edge: ResolvedChoiceEdge;
    readonly checkedStyle: ViewStyle | null;
    readonly radioStyle: ViewStyle | null;
  };
  dot: {
    readonly inset: number;
    readonly hover: number;
    readonly pressed: number;
    readonly dot: (container: number) => {
      readonly size: number;
      readonly hover: number;
      readonly pressed: number;
    };
    readonly edge: { readonly width: number; readonly color: string } | null;
    readonly color: string | null;
  };
  switch: {
    readonly width: number;
    readonly height: number;
    readonly smallWidth: number;
    readonly smallHeight: number;
    readonly trackOffFace: string;
    readonly edge: ResolvedSwitchEdge;
    readonly thumbWidth: number;
    readonly thumbHeight: number;
    readonly thumbSmallWidth: number;
    readonly thumbSmallHeight: number;
    readonly thumbOnWidth: number;
    readonly thumbOnHeight: number;
    readonly thumbPressWidth: number;
    readonly thumbPressHeight: number;
    readonly thumbHoverWidth: number;
    readonly thumbHoverHeight: number;
    readonly thumbPressOpacity: number;
    readonly thumbStyle: (checked: boolean) => ViewStyle;
    readonly thumbFace: (checked: boolean) => ResolvedFace | null;
  };
  track: {
    readonly face: string;
    readonly shadow: string | undefined;
    readonly hasShade: boolean;
  };
  fill: {
    readonly gradient: string | null;
    readonly edge: string | null;
    readonly highlight: string | null;
    readonly style: ViewStyle;
  };
  slider: {
    readonly height: number;
    readonly band: number;
    readonly thumbWidth: number;
    readonly thumbHeight: number;
    readonly thumbDraggingWidth: number;
    readonly thumbDraggingHeight: number;
    readonly thumbDraggingOpacity: number;
    readonly thumbStyle: ViewStyle;
    readonly thumbFace: ResolvedFace | null;
    readonly thumbDraggingFace: string | null;
    readonly hasThumbEdge: boolean;
    readonly thumbEdgeColor: string | null;
    readonly thumbShadow: string | undefined;
  };
  progress: {
    readonly height: number;
    readonly thinHeight: number;
  };
  scrollbar: { readonly thickness: number };
  splitter: { readonly handleWidth: number };
  chart: {
    readonly markSize: number;
    readonly markRing: number;
    readonly legendSize: number;
    readonly legendCorner: number;
  };
  spinner: { readonly trackOpacity: number };
  popup: { readonly corner: number };
  list: {
    readonly highlightClass: (withEdge?: boolean) => string;
    readonly selectedClass: string;
    readonly selectedFillClass: string;
    readonly fillClass: string;
    readonly edgeClass: string | null;
    readonly hoverClass: string;
    readonly hover: string;
    readonly highlightInk: string;
    readonly selectedInk: string;
    readonly option: {
      readonly highlightClass: (withEdge?: boolean) => string;
      readonly fillClass: string;
      readonly edgeClass: string | null;
      readonly highlightInk: string;
    };
  };
  tabs: {
    readonly track: ResolvedTrack;
    readonly indicator: ResolvedSurface;
    readonly selectedWeight: number | null;
  };
  toolbar: { readonly track: ResolvedTrack };
  well: { readonly edge: string | null };
}
