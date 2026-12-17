// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

export interface TierHeights {
  readonly sm: number;
  readonly md: number;
  readonly lg: number;
}

export interface TierControlSpacing {
  readonly padding: number;
  readonly gap: number;
}

const terminalHeightsCache = new Map<number, TierHeights>();
const terminalSpacingCache = new Map<number, TierControlSpacing>();

export function controlHeights<T extends TierHeights>(
  inTerminal: boolean,
  tierHeights: T,
  row: number,
): T | TierHeights {
  if (!inTerminal) return tierHeights;
  let cached = terminalHeightsCache.get(row);
  if (cached === undefined) {
    cached = Object.freeze({ sm: row, md: row, lg: row });
    terminalHeightsCache.set(row, cached);
  }
  return cached;
}

export function controlSpacing<T extends TierControlSpacing>(
  inTerminal: boolean,
  tierControl: T,
  column: number,
): T | TierControlSpacing {
  if (!inTerminal) return tierControl;
  let cached = terminalSpacingCache.get(column);
  if (cached === undefined) {
    cached = Object.freeze({ padding: column, gap: column });
    terminalSpacingCache.set(column, cached);
  }
  return cached;
}
