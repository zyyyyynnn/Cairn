// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewStyle } from "nsh";
import { reduceMotion } from "nsh";

import type { AnyColorKey } from "../schema";
import { alpha, colors, resolveColor } from "./colors";
import { hitTarget } from "./metrics";
import { motion } from "./motion";
import { activeSpec, cache, terminal } from "./state";
import { compileSurfaceLayer, mergeSurfaceSpec, surface, surfaceShadow } from "./surfaces";

function stateLayerColor(
  kind: "hover" | "pressed",
  ink: AnyColorKey = "foreground",
): string | undefined {
  const fb = activeSpec().feedback;
  const opacity = kind === "hover" ? fb.hover.overlay : fb.press.overlay;
  if (opacity <= 0) return undefined;
  return alpha(resolveColor(ink) ?? colors.foreground, opacity);
}

function stateLayerStyle(kind: "hover" | "pressed", ink: AnyColorKey = "foreground"): ViewStyle {
  const m = cache();
  const key = `${kind}:${ink}`;
  const cached = m.washes.get(key);
  if (cached !== undefined) return cached;
  const wash = stateLayerColor(kind, ink);
  const style: ViewStyle = wash
    ? { backgroundImage: `linear-gradient(180deg, ${wash} 0%, ${wash} 100%)` }
    : {};
  m.washes.set(key, style);
  return style;
}

export const HALO_ALPHA = 0.3;

export const RING_SEPARATOR = 1;

export interface FocusRingValues {
  style: "halo" | "outline" | "double" | "underline";
  width: number;
  offset: number;
  haloOpacity?: number;
}

export interface FocusRingOptions {
  ink?: string;
  offset?: number;
  inset?: boolean;
  values?: FocusRingValues;
}

export const feedback = {
  hoverStyle(ink: AnyColorKey = "foreground"): ViewStyle {
    const fb = activeSpec().feedback.hover;
    if (fb.overlay > 0) return stateLayerStyle("hover", ink);
    return { backgroundColor: resolveColor(fb.fill) ?? "transparent" };
  },
  get hoverClass(): string {
    const fb = activeSpec().feedback.hover;
    const fill = fb.overlay > 0 ? stateLayerColor("hover") : resolveColor(fb.fill);
    return fill ? `hover:bg-[color:${fill.replace(/\s+/g, "_")}]` : "";
  },
  get pressClass(): string {
    const fill = stateLayerColor("pressed") ?? alpha(colors.foreground, activeSpec().feedback.press.tint);
    return `active:bg-[color:${fill.replace(/\s+/g, "_")}]`;
  },
  hoverSurface(ink: AnyColorKey = "foreground"): ViewStyle {
    const fb = activeSpec().feedback.hover;
    if (fb.overlay > 0) return stateLayerStyle("hover", ink);
    return compileSurfaceLayer(mergeSurfaceSpec(fb.surface)).style;
  },
  get hoverFaceOpacity(): number {
    return activeSpec().feedback.hover.faceOpacity;
  },
  get hoverDestructiveTint(): number {
    return activeSpec().feedback.hover.destructiveTint;
  },
  get hoverGrow(): number {
    return activeSpec().feedback.hover.grow;
  },
  press(
    intent: "surface" | "primary" | "ghost" | "outline" | "destructive" = "surface",
    o?: { compact?: boolean; also?: string; ink?: AnyColorKey; outlineBorder?: string },
  ): { readonly activeStyle: ViewStyle; readonly transition: ViewStyle } {
    const p = activeSpec().feedback.press;
    const sink = o?.compact ? p.compactScale : p.scale;
    const transform = (() => {
      if (reduceMotion() || p.scale >= 1) return undefined;
      const list: NonNullable<ViewStyle["transform"]> = [];
      list.push({ scale: sink });
      if (p.translateY !== 0) list.push({ translateY: p.translateY });
      return list;
    })();
    const transitionProp = o?.also ? `${o.also}, transform` : "transform";
    const transition = motion.transition(transitionProp, "press");

    let shade: ViewStyle = {};
    if (p.overlay > 0) {
      shade = stateLayerStyle("pressed", o?.ink ?? "foreground");
    } else if (intent === "primary") {
      const pressedBg = resolveColor(p.primary.background);
      if (pressedBg !== null) {
        shade = {
          ...surface("primary").style,
          opacity: p.primary.opacity,
          backgroundColor: pressedBg,
          backgroundImage: "none",
          borderColor: "transparent",
          boxShadow: surfaceShadow("primary") ?? "none",
        };
      } else {
        shade = { ...surface("primary").style, opacity: p.primary.opacity };
      }
    } else if (intent === "destructive") {
      shade = { backgroundColor: alpha(colors.destructive, p.destructiveTint), boxShadow: "none" };
    } else if (intent === "ghost") {
      shade = {
        backgroundColor: alpha(resolveColor(o?.ink ?? "foreground") ?? colors.foreground, p.tint),
      };
    } else if (intent === "outline") {
      shade = {
        ...compileSurfaceLayer(mergeSurfaceSpec(p.surface)).style,
        ...(o?.outlineBorder ? { borderColor: o.outlineBorder } : {}),
      };
    } else {
      shade = compileSurfaceLayer(mergeSurfaceSpec(p.surface)).style;
    }

    return {
      activeStyle: transform ? { ...shade, transform } : shade,
      transition,
    };
  },
  pressedInk(intent: "primary" | "surface"): string {
    const p = activeSpec().feedback.press;
    if (intent === "primary") {
      return resolveColor(p.primary.foreground) ?? surface("primary").ink;
    }
    return compileSurfaceLayer(mergeSurfaceSpec(p.surface)).ink;
  },
  focusRing(o?: FocusRingOptions): ViewStyle {
    const stated = activeSpec().feedback.focus;
    const f = o?.values ?? stated;
    const ring = o?.ink ?? colors.ring;
    if (f.style === "underline") {
      return { boxShadow: "inset 0 -" + f.width + "px 0 " + ring };
    }
    const offset = o?.inset ? -f.width : (o?.offset ?? f.offset);
    const haloOpacity = f.haloOpacity ?? stated.haloOpacity ?? HALO_ALPHA;
    const base: ViewStyle = {
      outlineStyle: "solid",
      outlineWidth: f.width,
      outlineColor: f.style === "halo" ? alpha(ring, haloOpacity) : ring,
      outlineOffset: offset,
    };
    if (f.style === "halo") return { borderColor: ring, ...base };
    if (f.style === "double") {
      const inner = resolveColor(stated.innerColor) ?? colors.card;
      return {
        ...base,
        outlineOffset: offset + RING_SEPARATOR,
        boxShadow: `0 0 0 ${RING_SEPARATOR}px ${inner}`,
      };
    }
    return base;
  },
  get disabled() {
    const d = activeSpec().feedback.disabled;
    const resolved = compileSurfaceLayer(mergeSurfaceSpec(d.surface));
    return {
      contentOpacity: d.contentOpacity,
      triggerOpacity: d.triggerOpacity,
      replaceFace: d.replaceFace,
      style: resolved.style,
      ink: resolved.ink,
    };
  },
  get passive() {
    return activeSpec().feedback.passive;
  },
  touchSlop(side: number): number | undefined {
    const hit = hitTarget();
    if (terminal || side >= hit) return undefined;
    return (hit - side) / 2;
  },
  get hoverOverlay() {
    return activeSpec().feedback.hover.overlay;
  },
  get pressOverlay() {
    return activeSpec().feedback.press.overlay;
  },
};

export const press = {
  get scale() {
    return activeSpec().feedback.press.scale;
  },
  get compactScale() {
    return activeSpec().feedback.press.compactScale;
  },
  get translateY() {
    return activeSpec().feedback.press.translateY;
  },
  get stretch() {
    return activeSpec().feedback.press.stretch;
  },
  get follow() {
    return activeSpec().feedback.press.follow;
  },
};
