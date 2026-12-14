// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.
import type { ViewStyle } from "nsh";

import type { ColorExpr, ControlsSpec, ModeOrFlat, TrackSpec } from "../schema";
import { colors, pairedInk, resolveColor, tints } from "./colors";
import { buttonCorner, resolveCorner, snapStroke } from "./metrics";
import { activeSpec, cache, readMode, readTiered } from "./state";
import {
  compileSurfaceLayer,
  type EdgeSides,
  faceColor,
  mergeSurfaceSpec,
  resolveEdge,
  resolveFaceExpr,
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

function paintClass(
  color: ModeOrFlat<ColorExpr>,
  variant: "bg" | "border",
  state?: "focus" | "hover" | "selected",
): string {
  const resolved = resolveColor(color) ?? colors.primary;
  return `${state ? `${state}:` : ""}${variant}-[color:${resolved.replace(/\s+/g, "_")}]`;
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
    const pressFace = resolveFaceExpr(b.pressed.face);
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
  spinner(c) {
    return { trackOpacity: c.spinner.trackOpacity };
  },
  popup(c) {
    return { corner: resolveCorner(c.popup.corner) };
  },
  list(c) {
    const highlight = c.list.item.highlight;
    const bgCls = paintClass(highlight, "bg", "focus");
    const edge = c.list.item.edge;
    const edgeFill = edge === "none" ? null : paintClass(edge, "border");
    const edgeCls = edgeFill === null ? null : `focus:${edgeFill}`;
    const hover = resolveColor(c.list.item.hover) ?? colors.accent;
    return {
      highlightClass: (withEdge = true) => (withEdge && edgeCls ? `${edgeCls} ` : "") + bgCls,
      selectedClass: paintClass(highlight, "bg", "selected"),
      fillClass: paintClass(highlight, "bg"),
      edgeClass: edgeFill,
      hoverClass: paintClass(c.list.item.hover, "bg", "hover"),
      hover,
      highlightInk: pairedInk(resolveColor(highlight), "accent") ?? colors.foreground,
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
  spinner: { readonly trackOpacity: number };
  popup: { readonly corner: number };
  list: {
    readonly highlightClass: (withEdge?: boolean) => string;
    readonly selectedClass: string;
    readonly fillClass: string;
    readonly edgeClass: string | null;
    readonly hoverClass: string;
    readonly hover: string;
    readonly highlightInk: string;
  };
  tabs: {
    readonly track: ResolvedTrack;
    readonly indicator: ResolvedSurface;
    readonly selectedWeight: number | null;
  };
}
