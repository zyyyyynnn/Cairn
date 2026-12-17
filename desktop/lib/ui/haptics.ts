// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { Haptics, isAvailable, type HapticImpact, type HapticNotification } from "nsh/mobile";

export function selectionHaptic(): void {
  if (!isAvailable) return;
  Haptics.selection();
}

export function impactHaptic(style: HapticImpact = "medium"): void {
  if (!isAvailable) return;
  Haptics.impact(style);
}

export function notificationHaptic(kind: HapticNotification = "success"): void {
  if (!isAvailable) return;
  Haptics.notification(kind);
}
