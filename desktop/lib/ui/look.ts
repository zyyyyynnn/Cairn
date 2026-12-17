// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { AccessibilityState, ImageStyle, TextStyle, ViewProps, ViewStyle } from "nsh";

import { type Live, read } from "./utils";

export const selectionClass = "selection:bg-primary/25";

export type PartMap = { [name: string]: string | null | undefined };

type PartClasses = string | PartMap | null | undefined;

export function mergeClasses<C extends { [K in keyof C]?: PartClasses }>(
  base: C,
  consumer?: C | null,
): C {
  if (consumer == null) return base;
  const merged: C = { ...base };
  for (const key of Object.keys(consumer) as (keyof C)[]) {
    const next = consumer[key];
    if (next === undefined) continue;
    if (next === null) {
      delete merged[key];
      continue;
    }
    const prior = merged[key];
    merged[key] = (
      typeof next === "string"
        ? (joinClass(typeof prior === "string" ? prior : "", next) ?? "")
        : mergePartMap(typeof prior === "object" && prior !== null ? prior : undefined, next)
    ) as C[keyof C];
  }
  return merged;
}

function mergePartMap(base: PartMap | undefined, consumer: PartMap): PartMap {
  const merged: PartMap = { ...base };
  for (const [name, classes] of Object.entries(consumer)) {
    if (classes === undefined) continue;
    if (classes === null) {
      delete merged[name];
      continue;
    }
    const prior = merged[name];
    merged[name] = joinClass(prior, classes) ?? "";
  }
  return merged;
}

export function joinClass(base: string, extra?: string | null): string;
export function joinClass(
  base: string | null | undefined,
  extra?: string | null,
): string | undefined;
export function joinClass(
  base: string | null | undefined,
  extra?: string | null,
): string | undefined {
  const prior = base || undefined;
  const next = extra || undefined;
  if (prior && next) return `${prior} ${next}`;
  return next ?? prior;
}

export type LookState =
  | "aria-busy"
  | "aria-invalid"
  | "hover"
  | "active"
  | "focus"
  | "focus-visible"
  | "focus-within"
  | "disabled"
  | "selected"
  | "checked"
  | "indeterminate"
  | "aria-pressed"
  | "aria-expanded";

export type LookVariant = LookState | `group-${LookState}` | `enabled:${LookState}`;

const CLASS_KEYS = {
  backgroundColor: "bg",
  backgroundImage: "bg",
  borderColor: "border",
  borderTopColor: "border-t",
  borderRightColor: "border-r",
  borderBottomColor: "border-b",
  borderLeftColor: "border-l",
  borderStartColor: "border-s",
  borderEndColor: "border-e",
  borderWidth: "border",
  borderTopWidth: "border-t",
  borderRightWidth: "border-r",
  borderBottomWidth: "border-b",
  borderLeftWidth: "border-l",
  borderStartWidth: "border-s",
  borderEndWidth: "border-e",
  borderRadius: "rounded",
  borderTopLeftRadius: "rounded-tl",
  borderTopRightRadius: "rounded-tr",
  borderBottomRightRadius: "rounded-br",
  borderBottomLeftRadius: "rounded-bl",
  borderTopStartRadius: "rounded-ss",
  borderTopEndRadius: "rounded-se",
  borderBottomStartRadius: "rounded-es",
  borderBottomEndRadius: "rounded-ee",
  color: "text",
  fontWeight: "font",
  tintColor: "tint",
  opacity: "opacity",
} as const;

type ClassKey = keyof typeof CLASS_KEYS;

export function tintClass(classes?: string | null): string | undefined {
  const names = (classes ?? "")
    .split(/\s+/)
    .filter((name) => name.slice(name.lastIndexOf(":") + 1).startsWith("tint-"));
  return names.length ? names.join(" ") : undefined;
}

const UNITLESS = new Set<ClassKey>(["opacity", "fontWeight"]);

export function weightClass(
  weight: TextStyle["fontWeight"] | null,
  state?: string,
): string | undefined {
  if (weight === undefined || weight === null) return undefined;
  const points = typeof weight === "number" ? weight : Number(weight);
  const base = Number.isFinite(points) ? `font-[${points}]` : `font-${weight}`;
  return state ? `${state}:${base}` : base;
}

export function stateClass(classes: string | null | undefined, state: LookVariant): string {
  return (classes ?? "")
    .split(/\s+/)
    .filter(Boolean)
    .map((name) => `${state}:${name}`)
    .join(" ");
}

export function lookStateClass<T extends ViewStyle | TextStyle | ImageStyle>(
  style: T | null | undefined,
  on: boolean,
  state?: LookState,
): string {
  return on ? lookClasses(style, state).class : "";
}

export function inkClass(color: TextStyle["color"], state?: LookState): string {
  return lookClasses({ color }, state).class;
}

export function lookClasses<T extends ViewStyle | TextStyle | ImageStyle>(
  style: T | null | undefined,
  state?: LookState,
): { class: string; rest: T | undefined } {
  if (!style) return { class: "", rest: undefined };
  const names: string[] = [];
  const rest: Record<string, unknown> = {};
  let restCount = 0;
  for (const [key, value] of Object.entries(style)) {
    const prefix = Object.hasOwn(CLASS_KEYS, key) ? CLASS_KEYS[key as ClassKey] : undefined;
    if (prefix === undefined || value === undefined || value === null) {
      if (value !== undefined) {
        rest[key] = value;
        restCount++;
      }
      continue;
    }
    if (typeof value === "number") {
      names.push(`${prefix}-[${value}${UNITLESS.has(key as ClassKey) ? "" : "px"}]`);
    } else if (typeof value === "string") {
      const arbitrary = value.trim().replace(/\s+/g, "_");
      names.push(
        key === "backgroundImage" && arbitrary === "none"
          ? `${prefix}-none`
          : `${prefix}-[${arbitrary}]`,
      );
    } else {
      rest[key] = value;
      restCount++;
    }
  }
  const at = state ? `${state}:` : "";
  return {
    class: names.map((name) => at + name).join(" "),
    rest: restCount ? (rest as T) : undefined,
  };
}

type StrokeSide = "all" | "top" | "right" | "bottom" | "left" | "start" | "end";

const STROKE_KEYS = {
  all: "borderWidth",
  top: "borderTopWidth",
  right: "borderRightWidth",
  bottom: "borderBottomWidth",
  left: "borderLeftWidth",
  start: "borderStartWidth",
  end: "borderEndWidth",
} as const;

export function strokeWidthClass(side: StrokeSide, width: number): string {
  return lookClasses({ [STROKE_KEYS[side]]: width } as ViewStyle).class;
}

export function hairlineSize(width: number, axis: "height" | "width" = "height"): string {
  return `${axis === "height" ? "h" : "w"}-[${width}px]`;
}

export function arbitraryValue(value: string): string {
  return value.replace(/\s+/g, "_");
}

type OrGetter<T> = Live<T | undefined>;

export function stateProps(
  state: OrGetter<AccessibilityState>,
  options?: { decorative?: OrGetter<boolean>; accessibilityState?: OrGetter<AccessibilityState> },
): Pick<
  ViewProps,
  "accessibilityState" | "accessibilityElementsHidden" | "importantForAccessibility"
> {
  return {
    get accessibilityState() {
      const own = read(state) ?? {};
      const app = read(options?.accessibilityState);
      return app ? { ...own, ...app } : own;
    },
    get accessibilityElementsHidden() {
      return read(options?.decorative);
    },
    get importantForAccessibility() {
      const decorative = read(options?.decorative);
      return decorative === undefined ? undefined : decorative ? "no-hide-descendants" : "auto";
    },
  };
}
