// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.
export type { AnyColorKey, MotionSpringSpec } from "./schema";

export { isDark, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "./runtime/state";

export { alpha, colors, pairedInk, resolveColor, tints } from "./runtime/colors";

export {
  CAPSULE_RADIUS,
  buttonCorner,
  controlHeight,
  cornerCurve,
  font,
  iconSize,
  metrics,
  rounded,
  shape,
  stroke,
} from "./runtime/metrics";

export { surface, surfaceBody, surfaceBorderWidth, surfaceHasEdgeLine } from "./runtime/surfaces";

export { animate, follow, motion, type Timing } from "./runtime/motion";

export { feedback } from "./runtime/feedback";

export { control } from "./runtime/controls";
