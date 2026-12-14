import type { AccessibilityNode } from "nsh/test";

export function hasSelectedResult(node: AccessibilityNode): boolean {
  return (node.role === "row" && node.selected) || node.children.some(hasSelectedResult);
}
