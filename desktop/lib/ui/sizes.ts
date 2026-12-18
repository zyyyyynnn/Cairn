// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { computed, fontScale, windowSize } from "nsh";

import { font, metrics, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "./theme";

export const density = {
  get title() {
    return font.size("title");
  },
  get note() {
    return font.size("detail");
  },
  get body() {
    return font.size("body");
  },
  get row() {
    return metrics.height.lg;
  },
  get pad() {
    return metrics.density.pad;
  },
  get gap() {
    return metrics.density.gap;
  },
};

interface ControlSizeSet {
  row: number;
  padding: number;
  gap: number;
  label: number;
  detail: number;
  control: number;
  check: number;
  tabs: number;
  line: number;
  clear: number;
}

const terminalSizes: ControlSizeSet = {
  row: TERMINAL_ROW,
  padding: 0,
  gap: TERMINAL_COLUMN,
  label: 14,
  detail: 12,
  control: 3 * TERMINAL_COLUMN,
  check: 12,
  tabs: TERMINAL_ROW,
  line: TERMINAL_ROW,
  clear: 2 * TERMINAL_COLUMN,
};

export const controlSize = {
  get row() {
    return terminal ? terminalSizes.row : metrics.height.lg;
  },
  get padding() {
    return terminal ? terminalSizes.padding : metrics.control.padding;
  },
  get gap() {
    return terminal ? terminalSizes.gap : metrics.control.gap;
  },
  get label() {
    return terminal ? terminalSizes.label : font.size("label");
  },
  get detail() {
    return terminal ? terminalSizes.detail : font.size("detail");
  },
  get control() {
    return terminal ? terminalSizes.control : metrics.icon.md;
  },
  get check() {
    return terminal ? terminalSizes.check : metrics.icon.sm;
  },
  get tabs() {
    return terminal ? terminalSizes.tabs : metrics.height.md;
  },
  get line() {
    return terminal ? terminalSizes.line : metrics.height.lg;
  },
  get clear() {
    return terminal ? terminalSizes.clear : metrics.icon.md;
  },
};

export const BAR_TEXT_CAP = 1.35;

export const CAPSULE_TEXT_CAP = 1.2;

export function textScaleCap(cap = BAR_TEXT_CAP): number {
  return Math.min(fontScale(), cap);
}

export function capsuleHeight(rest: number, cap = BAR_TEXT_CAP): number {
  return Math.max(rest, Math.round(rest * textScaleCap(cap)));
}

const NARROW = 600;

const narrow = computed(() => !terminal && windowSize().width < NARROW);

export const narrowWindow = () => narrow();
