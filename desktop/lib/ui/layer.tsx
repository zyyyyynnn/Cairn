// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, MacOSProps, ViewStyle, WindowsProps } from "nsh";
import { signal, untracked } from "nsh";

import {
  LAYERS,
  layerSurface,
  layerSurfaceBody,
  type ResolvedSurface,
  type SurfaceLayerName,
} from "./theme";

const POPUP = { host: "popup" } as const;

export interface LayerMaterial {
  readonly popupMacos?: MacOSProps;
  readonly popupWindows?: WindowsProps;
  readonly style: ViewStyle;
}

export function layerMaterial(
  layer: SurfaceLayerName,
  options?: { readonly elevation?: boolean },
): LayerMaterial {
  const look =
    options?.elevation === false ? layerSurfaceBody(layer, POPUP) : layerSurface(layer, POPUP);
  return {
    ...(look.platformProps.macos ? { popupMacos: look.platformProps.macos } : {}),
    ...(look.platformProps.windows ? { popupWindows: look.platformProps.windows } : {}),
    style: { ...look.materialStyle },
  };
}

export function layerFrameLook(layer: SurfaceLayerName): ResolvedSurface {
  const look = layerSurface(layer, POPUP);
  return { ...look, style: look.materialStyle, platformProps: {} };
}

type LayerDraw = () => JSX.Element;

interface LayerEntry {
  readonly id: number;
  readonly layer: SurfaceLayerName;
  readonly draw: LayerDraw;
}

let nextLayerId = 0;

const openModalRoots = signal<readonly object[]>([]);
const registeredLayers = signal<readonly LayerEntry[]>([]);

// Layer membership follows component lifecycle, so registry mutations are deliberate untracked writes.
export function setModalRootOpen(root: object, open: boolean): void {
  const roots = untracked(openModalRoots);
  const present = roots.includes(root);
  if (open === present) return;
  untracked(() => openModalRoots.set(open ? [...roots, root] : roots.filter((item) => item !== root)));
}

export function isTopModalRoot(root: object): boolean {
  return openModalRoots().at(-1) === root;
}

export function hasModalRoot(): boolean {
  return openModalRoots().length > 0;
}

export function registerLayer(layer: SurfaceLayerName, draw: LayerDraw): () => void {
  const entry: LayerEntry = { id: nextLayerId++, layer, draw };
  untracked(() => registeredLayers.set([...untracked(registeredLayers), entry]));
  return () => untracked(() => registeredLayers.set(untracked(registeredLayers).filter((item) => item !== entry)));
}

export function Layers() {
  const ordered = () =>
    [...registeredLayers()].sort((a, b) => LAYERS[a.layer].order - LAYERS[b.layer].order);
  return (
    <Each of={ordered()} key={(entry: LayerEntry) => entry.id}>
      {(entry) => entry().draw()}
    </Each>
  );
}
