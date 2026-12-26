// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewStyle } from "nsh";

import {
  activeSpec,
  colors,
  feedback,
  HALO_ALPHA,
  resolveColor,
  RING_SEPARATOR,
  type FocusRingValues,
} from "./theme";
import { arbitraryValue, lookClasses, stateClass, type LookState, type LookVariant } from "./look";

type FocusState = "focus" | "focus-within" | "focus-visible";

type FocusTone = "ring" | "primary-ink" | "destructive";

interface FocusRingClassOptions {
  tone?: FocusTone;
  offset?: number;
  inset?: boolean;
  values?: FocusRingValues;
  rest?: boolean;
}

const activeRing = (values?: FocusRingValues): FocusRingValues =>
  values ?? activeSpec().feedback.focus;

const ringOffset = (ring: FocusRingValues, o?: { offset?: number; inset?: boolean }): number =>
  o?.inset ? -ring.width : (o?.offset ?? ring.offset);

export function focusRingClass(
  state: FocusState | `group-${FocusState}` = "focus-visible",
  o?: FocusRingClassOptions,
): string {
  const ring = activeRing(o?.values);
  const tone = o?.tone ?? "ring";
  if (ring.style === "underline") {
    const ink = tone === "destructive" ? colors.destructive
      : tone === "primary-ink" ? colors.primaryInk
      : colors.ring;
    const line = `shadow-[${arbitraryValue(`inset 0 -${ring.width}px 0 ${ink}`)}]`;
    return o?.rest ? `shadow-none ${state}:${line}` : `${state}:${line}`;
  }
  const offset = ringOffset(ring, o);
  const focusOffset = ring.style === "double" ? offset + RING_SEPARATOR : offset;
  const prefix = o?.rest ? "" : `${state}:`;
  const parts = [
    `${prefix}outline-[${ring.width}px]`,
    `${prefix}outline-offset-[${o?.rest ? offset : focusOffset}px]`,
  ];
  if (o?.rest) parts.push(`outline-${tone}/0`);
  if (ring.style === "halo") {
    const haloOpacity = ring.haloOpacity ?? activeSpec().feedback.focus.haloOpacity ?? HALO_ALPHA;
    parts.push(`${state}:outline-${tone}/[${haloOpacity}]`);
    return parts.join(" ");
  }
  parts.push(`${state}:outline-${tone}`);
  if (ring.style === "double") {
    const inner = resolveColor(activeSpec().feedback.focus.innerColor) ?? colors.card;
    if (o?.rest) parts.push(`${state}:outline-offset-[${focusOffset}px]`);
    parts.push(`${state}:shadow-[0_0_0_${RING_SEPARATOR}px_${arbitraryValue(inner)}]`);
  }
  return parts.join(" ");
}

export function disabledFace(): ViewStyle | null {
  return feedback.disabled.replaceFace ? feedback.disabled.style : null;
}

export function disabledClass(state = "disabled"): string {
  const fade = `opacity-[${feedback.disabled.contentOpacity}]`;
  return state ? `${state}:${fade}` : fade;
}

export function disabledFadeClass(state = "disabled"): string {
  return feedback.disabled.replaceFace ? "" : disabledClass(state);
}

export function disabledFaceClass(
  face: ViewStyle | null | undefined,
  state: LookState = "disabled",
): string {
  const faceClass = face ? lookClasses(face, state).class : "";
  return [faceClass, disabledFadeClass(state)].filter(Boolean).join(" ");
}

export function pressedClass(state = "enabled:active"): string {
  return `${state}:opacity-[${feedback.passive.pressedOpacity}]`;
}

export function enabledStateClass(
  disabled: boolean,
  style: ViewStyle | null | undefined,
  state: LookState,
): string | undefined {
  return disabled ? undefined : lookClasses(style, state).class;
}

export function fillInkClass(ink: string | undefined, state?: LookVariant): string {
  if (!ink || ink === resolveColor(colors.foreground)) return "";
  const plain = lookClasses({ color: ink }).class;
  return state ? stateClass(plain, state) : plain;
}
