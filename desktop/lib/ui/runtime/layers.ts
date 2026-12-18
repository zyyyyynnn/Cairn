// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { MacOsBackdrop } from "nsh";

import type { MaterialSpec, ShadowPart, SurfaceRole } from "../schema";
import type { MaterialHost, MaterialMode, MaterialModeOptions } from "./surfaces";

export type Layer =
  | "base"
  | "sticky"
  | "chrome"
  | "dock"
  | "modal"
  | "popover"
  | "toast"
  | "tooltip";

export interface LayerSpec {
  readonly order: number;
  readonly role: SurfaceRole | null;
  readonly touchRole: SurfaceRole | null;
  readonly host: { readonly desktop: MaterialHost; readonly touch: MaterialHost };
  readonly windowLevel: boolean;
  readonly scrim: boolean;
  readonly shadow: ShadowPart | null;
}

export const LAYERS: Readonly<Record<Layer, LayerSpec>> = {
  base: {
    order: 0,
    role: null,
    touchRole: null,
    host: { desktop: "view", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: null,
  },
  sticky: {
    order: 1,
    role: null,
    touchRole: null,
    host: { desktop: "view", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: null,
  },
  chrome: {
    order: 2,
    role: "chrome",
    touchRole: "chrome",
    host: { desktop: "view", touch: "view" },
    windowLevel: true,
    scrim: false,
    shadow: null,
  },
  dock: {
    order: 3,
    role: "glass",
    touchRole: "glass",
    host: { desktop: "view", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: "md",
  },
  modal: {
    order: 4,
    role: "modal",
    touchRole: "modal",
    host: { desktop: "view", touch: "view" },
    windowLevel: false,
    scrim: true,
    shadow: "xl",
  },
  popover: {
    order: 5,
    role: "overlay",
    touchRole: "modal",
    host: { desktop: "popup", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: "lg",
  },
  toast: {
    order: 6,
    role: "overlay",
    touchRole: "overlay",
    host: { desktop: "view", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: "lg",
  },
  tooltip: {
    order: 7,
    role: "hint",
    touchRole: "hint",
    host: { desktop: "popup", touch: "view" },
    windowLevel: false,
    scrim: false,
    shadow: "sm",
  },
};

function supportsGlassEffect(platformOs: string, version: string): boolean {
  if (platformOs !== "ios" && platformOs !== "macos" && platformOs !== "android") return false;
  const major = Number.parseInt(version, 10);
  if (!Number.isFinite(major) || major <= 0) return true;
  return platformOs === "android" ? major >= 33 : major >= 26;
}

function materialLadder(
  platformOs: string,
  version: string,
  host: MaterialHost,
  nested: boolean,
  windowLevel: boolean,
  glassAllowed: boolean,
  spec: MaterialSpec | null | undefined,
  options: MaterialModeOptions,
): MaterialMode {
  if (nested || options.terminal || spec == null) return "opaque";
  if (spec.glass !== undefined && glassAllowed && supportsGlassEffect(platformOs, version)) {
    return "glass";
  }
  switch (platformOs) {
    case "ios":
      return host === "popup" ? "css" : "native";
    case "macos":
      return "native";
    case "android":
      return "opaque";
    case "windows":
      if (host === "popup") return "native";
      return host === "view" && !windowLevel ? "css" : "opaque";
    case "web":
    case "linux":
      return "css";
    default:
      return "opaque";
  }
}

export function layerMaterialMode(
  platformOs: string,
  version: string,
  layer: Layer,
  host: MaterialHost,
  nested: boolean,
  spec: MaterialSpec | null | undefined,
  options: MaterialModeOptions,
): MaterialMode {
  const layerSpec = LAYERS[layer];
  const glassAllowed = layerSpec.role === "chrome" || layerSpec.role === "glass";
  return materialLadder(
    platformOs,
    version,
    host,
    nested,
    layerSpec.windowLevel,
    glassAllowed,
    spec,
    options,
  );
}

export function materialMode(
  platformOs: string,
  version: string,
  place: Layer,
  nested = false,
  spec: MaterialSpec | null | undefined = null,
  options: MaterialModeOptions = {},
): MaterialMode {
  const layer = LAYERS[place];
  const touch = options.touch ?? false;
  const host = touch ? layer.host.touch : layer.host.desktop;
  return layerMaterialMode(platformOs, version, place, host, nested, spec, options);
}

function macosMaterialName(
  layer: Layer,
  touch: boolean,
): NonNullable<MacOsBackdrop["material"]> | undefined {
  switch (layer) {
    case "chrome":
      return "sidebar";
    case "dock":
      return "hudWindow";
    case "modal":
      return "sheet";
    case "popover":
      return touch ? "sheet" : "menu";
    case "toast":
      return "popover";
    case "tooltip":
      return "toolTip";
    default:
      return undefined;
  }
}

export function macosMaterial(
  layer: Layer,
  host: MaterialHost,
  touch = false,
): MacOsBackdrop | null {
  const material = macosMaterialName(layer, touch);
  if (material === undefined) return null;
  const behindWindow = host === "popup" || layer === "chrome";
  return {
    material,
    blending: behindWindow ? "behindWindow" : "withinWindow",
    ...(host === "popup" ? { state: "active" as const } : {}),
  };
}
