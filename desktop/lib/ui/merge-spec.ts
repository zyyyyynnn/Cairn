// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { isMaterialRecipe, isPairedPreset } from "./materials";

const isPlainObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

export const isAtomicThemeValue = (v: Record<string, unknown>): boolean =>
  ("color" in v &&
    typeof v.color === "string" &&
    "alpha" in v &&
    Object.keys(v).every((k) => k === "color" || k === "alpha")) ||
  ("tint" in v && typeof v.tint === "string") ||
  ("surface" in v && typeof v.surface === "string" && Object.keys(v).length === 1) ||
  ("duration" in v && typeof v.duration === "number" && "easing" in v) ||
  ("stiffness" in v && typeof v.stiffness === "number" && "damping" in v) ||
  ("blur" in v &&
    typeof v.blur === "string" &&
    Object.keys(v).every((k) => k === "blur" || k === "glass" || k === "tint")) ||
  isMaterialRecipe(v) ||
  isPairedPreset(v);

export function mergeSpec<T>(base: T, patch: unknown): T {
  if (patch === undefined) return base;
  if (patch === null || typeof patch !== "object" || Array.isArray(patch)) return patch as T;
  if (!isPlainObject(base) || !isPlainObject(patch)) return patch as T;
  if (isAtomicThemeValue(patch) || isAtomicThemeValue(base)) return patch as T;
  const out: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(patch)) {
    if (v === undefined) continue;
    out[k] = k in base ? mergeSpec(base[k], v) : v;
  }
  return out as T;
}
