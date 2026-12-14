// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { ViewStyle } from "nsh";

import { colors, feedback, resolveColor } from "./theme";
import { lookClasses, stateClass, type LookVariant } from "./look";

export function disabledStyle(): ViewStyle {
  return { opacity: feedback.disabled.contentOpacity };
}

export function disabledFade(): ViewStyle {
  return feedback.disabled.replaceFace ? {} : disabledStyle();
}

export function fillInkClass(ink: string | undefined, state?: LookVariant): string {
  if (!ink || ink === resolveColor(colors.foreground)) return "";
  const plain = lookClasses({ color: ink }).class;
  return state ? stateClass(plain, state) : plain;
}
