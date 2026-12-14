import { AnimatedValue, Canvas, computed, effect, pixelRatio, Scroll, signal, Text, untracked, View, type CanvasRenderingContext2D, type ScrollRef } from "nsh";
import { windowState } from "nsh/desktop";
import { Icon } from "nsh-icon";
import { ChevronLeft, ChevronRight, Plus, Search, X } from "nsh-icon-lucide";
import { IconButton } from "../components/ui/button";
import { Tabs, TabsList, TabsTrigger } from "../components/ui/tabs";
import { tooltipBubble } from "../components/ui/tooltip";
import { alpha, colors, control } from "../lib/ui/theme";
import type { WindowPreferences } from "./preferences";
import { shellLayout } from "../lib/shell-layout";
import { fadeTiming } from "../lib/shell-motion";

const radius = shellLayout.panelRadius;
const scrollButtonWidth = 32;
const addWidth = 36;
const labelGap = 6;
const closeSize = 16;
const closeInset = shellLayout.panelInset;
const closeBox = {
  position: "absolute", right: closeInset, top: (shellLayout.titleHeight - closeSize) / 2,
  width: closeSize, height: closeSize, padding: 0,
} as const;
const separatorColor = () => alpha(colors.foreground, 0.3);
const hairline = () => 1 / pixelRatio();

function tabContour(cx: CanvasRenderingContext2D, x: number, width: number, height: number,
  top: number, leftEar: number, rightEar: number, fill: string) {
  const right = x + width;
  cx.beginPath();
  cx.moveTo(x - leftEar, height);
  if (leftEar) cx.arcTo(x, height, x, height - leftEar, leftEar);
  cx.lineTo(x, top + radius);
  cx.arcTo(x, top, x + radius, top, radius);
  cx.lineTo(right - radius, top);
  cx.arcTo(right, top, right, top + radius, radius);
  cx.lineTo(right, height - rightEar);
  if (rightEar) cx.arcTo(right, height, right + rightEar, height, rightEar);
  cx.lineTo(right + rightEar, height);
  cx.closePath();
  cx.fillStyle = fill;
  cx.fill();
}

const tabIcons = { search: Search };

type Label = WindowPreferences["label"];
export interface DocumentTab {
  readonly id: string;
  readonly module: keyof typeof tabIcons;
  title(label: Label): string;
  canBack(): boolean;
  canForward(): boolean;
  back(): void;
  forward(): void;
}

export function DocumentTabs(props: {
  tabs: DocumentTab[]; active: DocumentTab; sidebar: boolean; label: Label; panelCorner: (value: number) => void;
  activate: (id: string) => void; add: () => void; close: (id: string) => void;
}) {
  const measured = signal(new Map<string, number>());
  const available = signal(0);
  const offset = signal(0);
  let strip: ScrollRef | undefined;
  const hovered = signal<string | null>(null);
  const faces = computed((previous?: Map<string, AnimatedValue>) => {
    const active = untracked(() => props.active.id);
    return new Map(props.tabs.map(tab => [tab.id, previous?.get(tab.id) ?? new AnimatedValue(tab.id === active ? 1 : 0)]));
  });
  let previousActive: string | undefined;
  effect(() => {
    const active = props.active.id;
    const weights = faces();
    if (previousActive !== undefined && previousActive !== active) {
      void weights.get(previousActive)?.timing(0, fadeTiming());
      void weights.get(active)?.timing(1, fadeTiming());
    }
    previousActive = active;
  });
  const slots = computed(() => {
    const widths = measured();
    let start = 0;
    return props.tabs.map(tab => {
      const width = widths.get(tab.id) ?? shellLayout.tabMinWidth;
      const slot = { id: tab.id, start, width };
      start += width;
      return slot;
    });
  });
  const activeSlot = () => slots().find(slot => slot.id === props.active.id)!;
  const contentWidth = () => {
    const last = slots()[slots().length - 1];
    return last.start + last.width;
  };
  const overflow = () => available() > 0 && contentWidth() + addWidth + scrollButtonWidth > available();
  const gutter = () => overflow() ? radius : 0;
  const viewport = () => overflow() ? Math.max(0, available() - addWidth - 2 * scrollButtonWidth) : contentWidth();
  const addPosition = () => (overflow() ? scrollButtonWidth : 0) + viewport();
  const hoveredPosition = signal<number | null>(null);
  const trackAdd = () => hoveredPosition.set(addPosition());
  const addMoved = () => hoveredPosition() !== null && hoveredPosition() !== addPosition();
  const maxOffset = () => contentWidth() + 2 * gutter() - viewport();
  const scroll = (position: number) => {
    if (position > 0 && position >= maxOffset()) strip?.scrollToEnd({ animated: false });
    else strip?.scrollTo({ x: Math.max(0, position), animated: false });
  };
  const updateWidth = (id: string, width: number) => {
    if (measured().get(id) !== width) {
      const next = new Map([...measured()].filter(([key]) => props.tabs.some(tab => tab.id === key)));
      next.set(id, width);
      measured.set(next);
    }
  };
  effect(() => {
    const { start, width } = activeSlot();
    const view = viewport();
    if (!view) return;
    const end = start + width + 2 * gutter();
    const position = untracked(offset);
    const target = start < position ? start :
      end > position + view ? end - view : position;
    scroll(target);
  });
  const leftRadius = (x: number) => {
    const navWidth = overflow() ? scrollButtonWidth : 0;
    const sidebarInset = props.sidebar ? 0 : shellLayout.sidebarWidth - shellLayout.panelInset;
    return Math.min(radius, Math.max(0, (x + navWidth + sidebarInset) / 2));
  };
  effect(() => props.panelCorner(leftRadius(gutter() + activeSlot().start - offset())));
  const topInset = () => windowState()?.mode === "normal" ? 4 + Math.ceil(pixelRatio()) / pixelRatio() : 4;
  const leadingGutter = () => !overflow() && !props.sidebar ? radius : 0;
  const trailingGutter = () => overflow() ? 0 : radius;
  return <View testID="document-tabs" focusable={false} class="flex-1 min-w-0 flex-row" style={{ height: shellLayout.titleHeight }}
    onLayout={({ bounds }) => available.set(bounds.size.width)}>
    <If when={overflow()}><View class="items-center justify-center" style={{ width: scrollButtonWidth }}>
      <IconButton icon={ChevronLeft} size="sm" {...shellLayout.compactIconButton} accessibilityLabel={props.label("tab_scroll_left")} testID="tab-scroll-left"
        tooltip={tooltipBubble(props.label("tab_scroll_left"), { placement: "bottom" })}
        disabled={offset() <= 0.5} onPress={() => scroll(offset() - viewport() * 0.8)} /></View></If>
    <View testID="tab-viewport" style={{ width: viewport(), height: shellLayout.titleHeight }}
      onWheel={event => {
        const delta = (event.delta.x || event.delta.y) * (event.deltaMode === "lines" ? 28 : 1);
        scroll(offset() + Math.max(-viewport() * 0.8, Math.min(viewport() * 0.8, delta)));
      }}>
      <Canvas accessible={false} style={{ position: "absolute", top: 0, bottom: 0, left: -leadingGutter(), right: -trailingGutter(), pointerEvents: "none" }} draw={(cx, size) => {
        const tabs = slots();
        const active = activeSlot();
        const draw = (slot: typeof active, fill: string, left: boolean, right: boolean) => {
          const x = gutter() + slot.start - offset();
          tabContour(cx, x + leadingGutter(), slot.width, size.height, topInset(), left && x >= 0 ? leftRadius(x) : 0,
            right && x + slot.width <= size.width - leadingGutter() ? radius : 0, fill);
        };
        const hot = tabs.find(slot => slot.id === hovered() && slot.id !== active.id);
        if (hot) {
          const index = tabs.indexOf(hot);
          draw(hot, control("list").hover, tabs[index - 1] !== active, tabs[index + 1] !== active);
        }
        for (const slot of tabs) {
          if (gutter() + slot.start + slot.width + radius < offset() || gutter() + slot.start - radius > offset() + size.width) continue;
          cx.globalAlpha = faces().get(slot.id)!;
          draw(slot, colors.card, true, true);
        }
        cx.globalAlpha = 1;
        cx.fillStyle = separatorColor();
        for (let i = 1; i < tabs.length; i++) {
          if ([tabs[i-1].id, tabs[i].id].some(id => id === active.id || id === hovered())) continue;
          cx.fillRect(gutter() + tabs[i].start - offset() + leadingGutter() - hairline(), 10, hairline(), 14);
        }
      }} />
      <Scroll ref={node => { strip = node; }} horizontal scrollbar={false} bounces={false}
        style={{ height: shellLayout.titleHeight }} contentClass="flex-row items-center" onScroll={event => offset.set(event.offset.x)}>
        <View style={{ width: gutter(), flexShrink: 0 }} />
        <Tabs value={props.active.id} onValueChange={props.activate}>
          <TabsList size="sm" showIndicator={false}
            style={{ height: shellLayout.titleHeight, padding: 0, gap: 0, borderWidth: 0, backgroundColor: "transparent" }}>
            <Each of={props.tabs} key={tab => tab.id}>{tab =>
              <View style={{ height: shellLayout.titleHeight, flexShrink: 0 }}
                onLayout={({ bounds }) => updateWidth(tab().id, bounds.size.width)}
                onMouseEnter={() => hovered.set(tab().id)} onMouseLeave={() => { if (hovered() === tab().id) hovered.set(null); }}
                onMouseUp={event => { if (event.button === "middle") props.close(tab().id); }}>
                <TabsTrigger value={tab().id} testID={tab().module + "-tab-" + tab().id} accessibilityLabel={tab().title(props.label)} tooltip={tooltipBubble(tab().title(props.label), { placement: "bottom" })}
                  style={{ height: shellLayout.titleHeight, minWidth: shellLayout.tabMinWidth, maxWidth: shellLayout.tabMaxWidth,
                    paddingLeft: shellLayout.contentInset, paddingRight: closeInset + closeSize + labelGap, borderWidth: 0, justifyContent: "flex-start" }}
                  hoverStyle={{ backgroundColor: "transparent" }} selectedStyle={{ backgroundColor: "transparent" }}>
                  <View class="flex-row items-center min-w-0" style={{ gap: shellLayout.itemGap, flexShrink: 1, transform: [{ translateY: -hairline() }] }}>
                    <View class="items-center justify-center shrink-0" style={{ width: shellLayout.iconSize }}>
                      <Icon icon={tabIcons[tab().module]} size={12} class="text-foreground" />
                    </View>
                    <Text class="min-w-0 text-foreground" style={{ fontSize: shellLayout.labelSize, flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>{tab().title(props.label)}</Text>
                  </View>
                </TabsTrigger>
                <If when={props.tabs.length > 1 && (props.active.id === tab().id || hovered() === tab().id)}>
                  <IconButton size="xs" icon={X} testID={"close-tab-" + tab().id} accessibilityLabel={props.label("tab_close") + " " + tab().title(props.label)}
                    tooltip={tooltipBubble(props.label("tab_close"), { placement: "bottom", shortcut: props.active.id === tab().id ? "Ctrl+W" : undefined })}
                    style={closeBox} hitSlop={closeInset}
                    onPress={() => props.close(tab().id)} />
                </If>
              </View>}</Each>
          </TabsList>
        </Tabs>
        <View style={{ width: gutter(), flexShrink: 0 }} />
      </Scroll>
    </View>
    <View class="items-center justify-center" style={{ width: addWidth, height: shellLayout.titleHeight }}>
      <View style={{ position: "absolute", left: 4, top: (shellLayout.titleHeight - 14) / 2, width: hairline(), height: 14, backgroundColor: separatorColor() }} />
      <IconButton icon={Plus} size="sm" testID="new-tab" accessibilityLabel={props.label("tab_new")}
        tooltip={tooltipBubble(props.label("tab_new"), { shortcut: "Ctrl+T", placement: "bottom" })}
        hitSlop={shellLayout.compactIconButton.hitSlop}
        style={[shellLayout.compactIconButton.style, addMoved() ? { transitionProperty: "transform" } : null]}
        hoverStyle={addMoved() ? { backgroundColor: "transparent" } : undefined}
        onMouseEnter={trackAdd} onMouseMove={trackAdd} onMouseLeave={() => hoveredPosition.set(null)} onPress={props.add} />
    </View>
    <If when={overflow()}><View class="items-center justify-center" style={{ width: scrollButtonWidth }}>
      <IconButton icon={ChevronRight} size="sm" {...shellLayout.compactIconButton} accessibilityLabel={props.label("tab_scroll_right")} testID="tab-scroll-right"
        tooltip={tooltipBubble(props.label("tab_scroll_right"), { placement: "bottom" })}
        disabled={offset() >= maxOffset() - 0.5} onPress={() => scroll(offset() + viewport() * 0.8)} /></View></If>
    <View testID="title-drag-space" desktop={{ windowDrag: true }} class="flex-1" />
  </View>;
}
