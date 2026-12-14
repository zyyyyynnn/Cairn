import { Haptics, isAvailable } from "nsh/mobile";

export function selectionHaptic(): void {
  if (!isAvailable) return;
  Haptics.selection();
}
