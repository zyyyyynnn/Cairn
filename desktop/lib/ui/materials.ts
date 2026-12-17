// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { BlurMaterial, MaterialPreset, MaterialRecipe, MaterialSpec, Mode } from "./schema";

export const GLASS_EDGE = {
  light: "#FFFFFF99",
  dark: "#FFFFFF2E",
} as const;

export const MATERIAL_PRESETS: Readonly<Record<string, MaterialPreset>> = {
  frosted: {
    light: {
      fill: "#FFFFFF59",
      blur: 24,
      saturate: 1.4,
      edge: "#FFFFFF8C",
    },
    dark: {
      fill: "#1C1C1E59",
      blur: 24,
      saturate: 1.4,
      edge: "#FFFFFF1F",
    },
  },
  liquid: {
    light: {
      fill: "#FFFFFF0F",
      blur: 4,
      saturate: 1.8,
      sheen: [
        { x: 0, y: 2, blur: 1, color: "#FFFFFFE6" },
        { x: 0, y: -2, blur: 1, color: "#FFFFFF59" },
        { x: 0, y: 0, blur: 28, color: "#FFFFFF59" },
      ],
    },
    dark: {
      fill: "#FFFFFF0A",
      blur: 4,
      saturate: 1.8,
      sheen: [
        { x: 0, y: 1, blur: 1, color: "#FFFFFF66" },
        { x: 0, y: -1, blur: 1, color: "#FFFFFF1F" },
        { x: 0, y: 0, blur: 24, color: "#FFFFFF1F" },
      ],
    },
  },
  satin: {
    light: {
      fill: "#FAF9F68C",
      blur: 48,
      edge: "#FFFFFF66",
    },
    dark: {
      fill: "#2C2C2E8C",
      blur: 48,
      edge: "#FFFFFF1F",
    },
  },
  clear: {
    light: {
      fill: "#FFFFFF0A",
      blur: 2,
      edge: "#FFFFFFB3",
      sheen: [{ x: 0, y: 1, blur: 0, color: "#FFFFFF" }],
    },
    dark: {
      fill: "#0000000A",
      blur: 2,
      edge: "#FFFFFF40",
      sheen: [{ x: 0, y: 1, blur: 0, color: "#FFFFFF40" }],
    },
  },
};

export const MATERIAL_FALLBACK: Readonly<Record<BlurMaterial, string>> = {
  ultraThin: "clear",
  thin: "clear",
  regular: "frosted",
  thick: "satin",
  chrome: "satin",
};

export function recipeOf(preset: MaterialPreset, mode: Mode): MaterialRecipe {
  return "light" in preset ? preset[mode] : preset;
}

export function findPreset(
  name: string,
  themeMaterials?: Readonly<Record<string, MaterialPreset>>,
): MaterialPreset | undefined {
  return themeMaterials?.[name] ?? MATERIAL_PRESETS[name];
}

export function fallbackOf(material: MaterialSpec): string {
  return material.glass !== undefined ? "liquid" : MATERIAL_FALLBACK[material.blur];
}

export function isMaterialRecipe(value: unknown): value is MaterialRecipe {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (typeof record.blur !== "number") return false;
  return Object.keys(record).every((key) =>
    ["fill", "gradient", "blur", "saturate", "edge", "sheen", "ink"].includes(key),
  );
}

export function isPairedPreset(
  value: unknown,
): value is { readonly light: MaterialRecipe; readonly dark: MaterialRecipe } {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (!Object.keys(record).every((key) => key === "light" || key === "dark")) return false;
  return isMaterialRecipe(record.light) && isMaterialRecipe(record.dark);
}
