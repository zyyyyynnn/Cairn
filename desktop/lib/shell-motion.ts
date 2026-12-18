import { cleanup, computed, effect, pixelRatio, reduceMotion, signal, untracked } from "nsh";
import { motion } from "./ui/theme";
import { shellLayout } from "./shell-layout";

export function fadeTiming() {
  return { duration: reduceMotion() ? 90 : motion.fast.duration, easing: motion.fast.timingFunction };
}

export function sidebarMotion(expanded: () => boolean) {
  const progress = signal(untracked(expanded) ? 1 : 0);
  effect(() => {
    const target = expanded() ? 1 : 0;
    if (reduceMotion()) return;
    const from = untracked(progress);
    if (from === target) return;
    const start = performance.now();
    const duration = Math.max(motion.fast.duration, motion.base.duration * Math.sqrt(Math.abs(target - from)));
    let frame = requestAnimationFrame(tick);
    function tick(now: number) {
      const remaining = Math.max(0, 1 - (now - start) / duration);
      progress.set(target + (from - target) * remaining * remaining);
      if (remaining) frame = requestAnimationFrame(tick);
    }
    cleanup(() => cancelAnimationFrame(frame));
  });

  // NSH lays out truncated text at commit time, so the input and columns share one pixel-aligned edge.
  return computed(() => {
    const t = reduceMotion() ? (expanded() ? 1 : 0) : progress();
    const scale = pixelRatio();
    const snap = (x: number) => Math.round(x * scale) / scale;
    const width = snap(shellLayout.sidebarWidth * t);
    const panelLeft = snap(shellLayout.panelInset + (shellLayout.sidebarWidth - shellLayout.panelInset) * t);
    return { width, gap: panelLeft - width, panelLeft, opacity: t * t };
  });
}
