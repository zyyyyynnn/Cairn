// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { AnimatedValue, cleanup, effect, Overlay, reduceMotion, signal, Text, View } from "nsh";
import { Toast, ToastManager, ToastStack, type ToastEntry, type ToastProps } from "nsh/base";
import { Icon } from "nsh-icon";
import { X } from "../../lib/icons";
import { hasModalRoot, registerLayer } from "../../lib/ui/layer";
import { colors, feedback, isDark, motion } from "../../lib/ui/theme";
import { ProgressRing } from "../progress-ring";
import { tooltipBubble } from "./tooltip";

const visibleCount = 3;
const lifetime = { info: 4000, action: 6000, warning: 6000, error: 8000 };
const cardHeight = 56;
const historyHeight = 40;
const stackMotion = () => ({
  duration: motion.base.duration, exitDuration: motion.fast.duration,
  collapsedPeek: 10, collapsedScaleStep: 0.125, collapsedVisible: visibleCount, expandedGap: 4,
});

export type ToastMessage = {
  id: string;
  kind: "info" | "warning" | "error";
  title: string;
  description?: string;
  action?: { label: string; run: () => void };
  escape?: "dismiss" | "passThrough";
};

export type ToastSink = { show(message: ToastMessage): void; dismiss(id: string): void };
type NoticeEntry = Pick<ToastEntry, "id" | "status"> & { message: ToastMessage };
type ToastRecord = { message: ToastMessage; duration: number; start?: number };

function toastRole(kind: ToastMessage["kind"]): ToastProps["role"] {
  return kind === "error" ? "alert" : "status";
}

export function createToasts() {
  const manager = new ToastManager(stackMotion());
  const shown = signal<NoticeEntry[]>([]);
  const expanded = signal(false);
  const focused = signal<string | null>(null);
  const elapsed = signal(0);
  const records = new Map<string, ToastRecord>();
  let last = performance.now();

  function sync() {
    shown.set(manager.visible(visibleCount).slice(-visibleCount).map(({ id, status }) =>
      ({ id, status, message: records.get(id)!.message })));
  }

  function tick() {
    const now = performance.now();
    const paused = expanded() || focused() !== null;
    const change = manager.advance(paused);
    if (!paused) elapsed.set(elapsed() + now - last);
    last = now;
    for (const id of change.presented) records.get(id)!.start = elapsed();
    for (const { id } of change.removed) {
      records.delete(id);
      if (focused() === id) focused.set(null);
    }
    if (change.changed) sync();
    if (manager.isEmpty()) expanded.set(false);
  }

  effect(() => {
    const items = shown();
    if (!items.length) return;
    if (items.every(item => item.status === "present")) {
      const timer = setInterval(tick, 1000 / 30);
      cleanup(() => clearInterval(timer));
      return;
    }
    let frame = requestAnimationFrame(advance);
    function advance() {
      frame = requestAnimationFrame(advance);
      tick();
    }
    cleanup(() => cancelAnimationFrame(frame));
  });

  function show(message: ToastMessage) {
    const duration = message.action && message.kind === "info" ? lifetime.action : lifetime[message.kind];
    records.set(message.id, { message, duration });
    manager.push(message.id, null, { timeout: duration });
    sync();
  }

  function dismiss(id: string) {
    if (!manager.dismiss(id)) return false;
    if (focused() === id) focused.set(null);
    sync();
    return true;
  }

  function dismissAll() {
    focused.set(null);
    expanded.set(false);
    manager.dismissAll();
    sync();
  }

  function invoke(id: string) {
    const action = records.get(id)?.message.action;
    if (action && dismiss(id)) action.run();
  }

  function progress(id: string) {
    const now = elapsed();
    const record = records.get(id);
    return record?.start == null ? 0 : Math.min(1, (now - record.start) / record.duration);
  }

  cleanup(() => manager.dispose());
  return { show, dismiss, dismissAll, invoke, shown, expanded, focused, progress };
}

type ToastControls = { queue: ReturnType<typeof createToasts>; dismissLabel: string };

export function Toaster(props: ToastControls & { blocked: boolean }) {
  const queue = props.queue;
  const newest = () => queue.shown().filter(item => item.status !== "ending").at(-1);
  const draw = () => <If when={queue.shown().length > 0}>
    <Overlay style={{ pointerEvents: "box-none", right: 20, bottom: 48 }}>
      <ToastStack testID="toast-stack" placement="bottomRight" motion={stackMotion()} style={{ width: 304 }}
        closeOnEscape={!props.blocked && newest()?.message.escape !== "passThrough"}
        onExpandedChange={({ expanded }) => queue.expanded.set(expanded)}
        onCancel={() => { const item = newest(); if (item) queue.dismiss(item.id); }}>
        <Each of={queue.shown()} key={item => item.id}>{item =>
          <Notice entry={item()} queue={queue} dismissLabel={props.dismissLabel}
            front={item().id === queue.shown().at(-1)?.id}
            incoming={!queue.expanded() && item().id === newest()?.id && item().id !== queue.shown().at(-1)?.id}
            stacked={queue.shown().length > 1} />}</Each>
      </ToastStack>
    </Overlay>
  </If>;
  effect(() => { cleanup(registerLayer("toast", draw)); });
  return <>{() => (hasModalRoot() ? null : draw())}</>;
}

function Dismiss(props: { label: string; id: string; queue: ToastControls["queue"]; enabled: boolean; stacked: boolean }) {
  const size = () => props.stacked ? 20 : 24;
  return <View class="bg-popover" style={{ borderRadius: size() / 2, flexShrink: 0,
    boxShadow: props.stacked ? "none" : "0 1px 5px rgba(0,0,0,0.10)" }}>
    <View role="button" testID={"toast-close-" + props.id} accessibilityLabel={props.label} focusable={props.enabled}
      hitSlop={3} onPress={() => props.queue.dismiss(props.id)} hoverStyle={feedback.hoverStyle()}
      focusVisibleStyle={feedback.hoverStyle()} activeStyle={feedback.press("ghost").activeStyle}
      class="items-center justify-center" style={{ width: size(), height: size(), borderRadius: size() / 2 }}>
      <Icon icon={X} size={props.stacked ? 13 : 15} class="text-muted-foreground" />
      <ProgressRing size={size()} fraction={reduceMotion() ? 0 : props.queue.progress(props.id)} />
    </View>
  </View>;
}

function Notice(props: ToastControls & { entry: NoticeEntry; front: boolean; incoming: boolean; stacked: boolean }) {
  const { queue } = props;
  const id = props.entry.id;
  const message = () => props.entry.message;
  const action = () => message().action;
  const summary = () => action() && message().description ? message().description! : message().title;
  const accessibleName = () => [message().title, message().description].filter(Boolean).join(". ");
  const titleInk = () => message().kind === "error" ? colors.destructive : colors.foreground;
  const ending = () => props.entry.status === "ending";
  const detailed = () => props.front || props.incoming;
  const exposed = () => detailed() || queue.expanded();
  const interactive = () => (props.front || queue.expanded()) && !ending();
  const twoLines = () => detailed() && !!message().description;
  const fullHeight = () => twoLines() || (!exposed() && !!queue.shown().at(-1)?.message.description);
  const fadingOut = () => props.front && ending() && props.stacked && !queue.expanded();
  const halfExit = motion.fast.duration / 2;
  const shift = new AnimatedValue(0);
  let wasHistory = false;
  effect(() => {
    const history = !props.front && queue.expanded();
    if (wasHistory && props.front && queue.expanded() && twoLines() && !reduceMotion()) {
      const omega = 2 * Math.PI / (stackMotion().duration / 1000);
      shift.set(cardHeight - historyHeight);
      void shift.spring(0, { stiffness: omega * omega, damping: 2 * omega, mass: 1 });
    }
    wasHistory = history;
  });
  cleanup(() => { void shift.stop(); });
  function enter() {
    if (props.stacked) return reduceMotion() ? null : "translate-y-1";
    return reduceMotion() ? "opacity-0" : "opacity-0 translate-y-2";
  }
  return <Toast testID={"toast-" + id} transitionStatus={props.entry.status}
    accessibilityLabel={accessibleName()} role={toastRole(message().kind)}
    startingClass={enter()}
    endingClass="opacity-0"
    swipingClass="transition-none" onDismissRequest={() => queue.dismiss(id)}
    style={{ transitionProperty: reduceMotion() ? "opacity" : "opacity, transform",
      transitionDuration: ending() ? motion.fast.duration : motion.base.duration, transitionTimingFunction: "ease-out" }}>
    <View accessibilityElementsHidden={!interactive()} style={{ pointerEvents: interactive() ? "auto" : "none" }}
      onFocusIn={() => queue.focused.set(id)}
      onFocusOut={() => { if (queue.focused() === id) queue.focused.set(null); }}>
      <If when={!props.stacked}>
        <View class="self-end mb-1">
          <Dismiss label={props.dismissLabel} id={id} queue={queue} enabled={interactive()} stacked={false} />
        </View>
      </If>
      <View class="bg-popover" style={{ borderRadius: detailed() ? 14 : 10, transform: [{ translateY: shift }],
        boxShadow: isDark() ? "inset 0 1px 0 rgba(255,255,255,0.065), 0 3px 14px rgba(0,0,0,0.24)"
          : "0 1px 3px rgba(0,0,0,0.045), 0 3px 14px rgba(0,0,0,0.075)" }}>
        <View class="flex-row items-center gap-2" style={{ opacity: exposed() && !fadingOut() ? 1 : 0,
          transitionProperty: "opacity", transitionDelay: props.incoming ? halfExit : 0,
          transitionDuration: props.incoming || fadingOut() ? halfExit : exposed() ? motion.fast.duration : 90,
          transitionTimingFunction: "ease-out",
          minHeight: fullHeight() ? cardHeight : historyHeight, paddingLeft: 14, paddingRight: 10 }}>
          <View class="flex-1 min-w-0 justify-center">
            <Text tooltip={tooltipBubble(accessibleName())} style={{ color: titleInk(), fontSize: detailed() ? 14 : 13,
              lineHeight: 20, numberOfLines: 1, textOverflow: detailed() ? "ellipsis" : "ellipsis-middle" }}>
              {detailed() ? message().title : summary()}
            </Text>
            <If when={twoLines()}>
              <Text tooltip={tooltipBubble(message().description!)} style={{ color: colors.mutedForeground,
                fontSize: 12, lineHeight: 18, numberOfLines: 1, textOverflow: "ellipsis-middle" }}>{message().description}</Text>
            </If>
          </View>
          <If when={action()}>{button =>
            <View role="button" testID={"toast-action-" + id} focusable={interactive()} accessibilityLabel={button().label}
              class="items-center justify-center px-2 rounded" style={{ minHeight: 28, flexShrink: 0 }}
              hoverStyle={feedback.hoverStyle()} focusVisibleStyle={feedback.hoverStyle()} activeStyle={feedback.press("ghost").activeStyle}
              onPress={() => { if (interactive()) queue.invoke(id); }}>
              <Text class="text-foreground" style={{ fontSize: 13 }}>{button().label}</Text>
            </View>}</If>
          <If when={props.stacked}>
            <Dismiss label={props.dismissLabel} id={id} queue={queue} enabled={interactive()} stacked />
          </If>
        </View>
      </View>
    </View>
  </Toast>;
}
