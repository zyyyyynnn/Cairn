// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { Theme, ViewStyle } from "nsh";
import {
  accentColor,
  colorScheme,
  computed,
  effect,
  pixelRatio,
  platform,
  reduceMotion,
  setTheme,
  shadersAvailable,
  signal,
} from "nsh";

import { withSystemAccent } from "../accent";
import { presetTheme } from "../preset";
import type {
  AppTheme,
  ElevationScale,
  ModeOrFlat,
  SurfaceLayer,
  SurfaceRole,
  SurfaceSpec,
  ThemeSpec,
  TieredOrFlat,
} from "../schema";
import type { ResolvedControlMap } from "./controls";
import type { ResolvedSurface } from "./surfaces";

export const terminal = platform.idiom === "terminal";
export const TERMINAL_ROW = 16;
export const TERMINAL_COLUMN = 8;
export const TERMINAL_GAP = 24;

export const tier: "pointer" | "touch" = platform.desktop ? "pointer" : "touch";

export const isDark = () => colorScheme() !== "light";

const selected = signal<AppTheme | null>(null);

export const activeTheme = (): AppTheme =>
  withSystemAccent(selected() ?? presetTheme, systemAccent());

export const activeSpec = (): ThemeSpec => activeTheme().spec;

function systemAccent(): string | null {
  return platform.os === "web" ? null : accentColor();
}

let selectedTheme: AppTheme | null = null;
let applied: AppTheme | null = null;

function applyTokens(theme: AppTheme | null): void {
  const effective = withSystemAccent(theme ?? presetTheme, systemAccent());
  const next = theme === null && effective === presetTheme ? null : effective;
  if (next === applied) return;
  applied = next;
  setTheme(next ? (next.theme as unknown as Theme) : null);
}

export function selectTheme(theme: AppTheme | null): void {
  selectedTheme = theme;
  applyTokens(theme);
  selected.set(theme);
}

effect(() => {
  void systemAccent();
  applyTokens(selectedTheme);
});

export function currentTheme(): string | null {
  const theme = selected();
  return theme === null ? null : theme.id;
}

let epochs = 0;
const epoch = computed(() => {
  void selected();
  void systemAccent();
  void colorScheme();
  void reduceMotion();
  void shadersAvailable();
  void pixelRatio();
  return ++epochs;
});

type CachedControls = { [K in keyof ResolvedControlMap]?: ResolvedControlMap[K] };

interface Memo {
  readonly tokens: Map<string, unknown>;
  readonly aliases: Map<string, string>;
  readonly colors: Map<string, string | null>;
  readonly tints: Map<string, string>;
  readonly charts: Map<number, string>;
  readonly surfaces: Map<string, ResolvedSurface>;
  readonly bodies: Map<string, ResolvedSurface>;
  readonly shadows: Map<SurfaceRole, ViewStyle["boxShadow"]>;
  readonly edgeFlags: Map<SurfaceRole, boolean>;
  readonly translucentFlags: Map<string, boolean>;
  readonly layers: WeakMap<SurfaceLayer, Map<string, ResolvedSurface>>;
  readonly merged: WeakMap<SurfaceSpec, SurfaceLayer>;
  readonly controls: CachedControls;
  readonly washes: Map<string, ViewStyle>;
  readonly transitions: Map<string, ViewStyle>;
  scale?: ElevationScale;
}

const newMemo = (): Memo => ({
  tokens: new Map(),
  aliases: new Map(),
  colors: new Map(),
  tints: new Map(),
  charts: new Map(),
  surfaces: new Map(),
  bodies: new Map(),
  shadows: new Map(),
  edgeFlags: new Map(),
  translucentFlags: new Map(),
  layers: new WeakMap(),
  merged: new WeakMap(),
  controls: {},
  washes: new Map(),
  transitions: new Map(),
});

let memo: Memo = newMemo();
let memoEpoch = -1;

export function cache(): Memo {
  const current = epoch();
  if (current !== memoEpoch) {
    memoEpoch = current;
    memo = newMemo();
  }
  return memo;
}

export function readMode<T>(val: ModeOrFlat<T>): T {
  if (typeof val === "object" && val !== null && "light" in val && "dark" in val) {
    return isDark() ? val.dark : val.light;
  }
  return val as T;
}

export function readTiered<T>(val: TieredOrFlat<T>): T {
  if (typeof val === "object" && val !== null && "pointer" in val && "touch" in val) {
    return val[tier];
  }
  return val as T;
}
