import { computed, fontScale, Image, OffscreenCanvas, openUrl, signal, Text, View, type TextStyle, type ViewRef } from "nsh";
import { Brand } from "cairn-native";
import { Icon } from "nsh-icon";
import { ArrowRight, ArrowUpRight, Check, CircleAlert, Download, RefreshCw, RotateCw } from "../lib/icons";
import { IconButton, iconButtonGlyph } from "../components/ui/button";
import { Panel } from "../components/panel";
import { ProgressRing } from "../components/progress-ring";
import { TooltipContent, tooltipBubble } from "../components/ui/tooltip";
import { colors, feedback, isDark } from "../lib/ui/theme";
import { shellLayout } from "../lib/shell-layout";
import type { Updates } from "./updates";
import type { Label } from "./window-chrome";
import { Wordmark } from "./wordmark";

const appIcon = "data:image/svg+xml," + encodeURIComponent(Brand.appIcon());

type AboutProps = { updates: Updates; label: Label; close: () => void };

const panelLayout = { width: 296, padding: 16 };
const numericText = { fontSize: 12, lineHeight: 16, fontVariant: ["tabular-nums"] } satisfies TextStyle;
const numbers = { ...numericText, numberOfLines: 1 };
const DOUBLE_CLICK_MS = 500;
const percentOf = (fraction: number) => Math.floor(fraction * 100);

function versionDetails(version: string, width: number, detail: string | null | undefined, ready: string | null) {
  const context = new OffscreenCanvas(1, 1).getContext("2d");
  context.font = `${numbers.fontSize * fontScale()}px system-ui`;
  const measure = (text: string) => context.measureText(text).width;
  const available = width - measure(version);
  const fits = (note: string) => measure(note) + measure("·") + 2 * shellLayout.panelInset <= available;
  if (ready) return { note: ready, hint: fits(ready) ? "" : version };
  if (detail && fits(detail)) return { note: detail, hint: "" };
  return { note: null, hint: [available < 0 && version, detail].filter(Boolean).join(" · ") };
}

function VersionLine(props: AboutProps) {
  const { label, updates } = props;
  const version = Brand.version();
  const width = signal(0);
  const outcome = () => updates.result()?.outcome;
  const recovery = () => updates.result()?.hint;
  const shown = () => updates.target();
  const activeDownload = () => updates.download();
  const progress = () => activeDownload()?.progress() ?? null;
  const target = () => {
    const active = activeDownload();
    if (active) {
      const current = progress();
      return active.kind === "app" || active.size || current?.fraction != null || current?.total
        ? active.version
        : null;
    }
    return outcome() === "available" || outcome() === "ready" ? shown()?.version ?? null : null;
  };
  const detail = () => {
    if (!activeDownload()) return shown()?.size;
    const current = progress();
    if (current?.fraction != null) return percentOf(current.fraction) + "%";
    return current?.received || shown()?.size;
  };
  const details = computed(() => {
    const next = target();
    if (!next || !width()) return null;
    const ready = outcome() === "ready" ? label("update_ready_short") : null;
    return versionDetails(next, width(), detail(), ready);
  });
  const hint = () => {
    const message = recovery();
    return message ? label(message) : details()?.hint;
  };
  const status = () => updates.title() ? label(updates.title()) : "";
  const accessibleSummary = () => {
    const message = recovery();
    const next = shown()?.version && shown()?.version !== version ? shown()?.version : null;
    return [version, status(), next, updates.transferred() || detail(), message && label(message)]
      .filter(Boolean).join(" · ");
  };
  const line = () => {
    if (activeDownload()) return target() ? status() : [status(), updates.transferred()].filter(Boolean).join(" · ");
    if (updates.busy() || recovery()) return status();
    if (outcome() === "current" || outcome() === "updated" || outcome() === "cancelled") return status();
    return version;
  };
  return <View testID="version-line" class="flex-row items-center gap-1 min-w-0 rounded"
    focusable={!!hint()} focusVisibleStyle={feedback.hoverStyle()}
    tooltip={<TooltipContent disabled={!hint()} side="bottom" style={{ maxWidth: panelLayout.width - 2 * panelLayout.padding }}>
      <Text style={{ ...numericText, flexShrink: 1 }}>{hint()}</Text>
    </TooltipContent>}>
    <If when={recovery()}><Icon icon={CircleAlert} class="text-destructive shrink-0" size={shellLayout.iconSize} /></If>
    <Text testID={updates.title() ? "update-status" : "about-version"} accessibilityLiveRegion={updates.busy() === "download" ? "none" : "polite"}
      accessibilityLabel={accessibleSummary()} class="text-muted-foreground" style={{ ...numbers, flexShrink: target() ? 0 : 1 }}>{line()}</Text>
    <If when={target()}>{next => <>
      <Icon icon={ArrowRight} class="text-muted-foreground shrink-0" size={shellLayout.iconSize} />
      <View class="flex-row flex-1 min-w-0 items-center" style={{ gap: shellLayout.panelInset }} onLayout={({ bounds }) => width.set(bounds.size.width)}>
        <Text testID="update-detail" class="text-foreground min-w-0" style={{ ...numbers, flexShrink: 1, textOverflow: "ellipsis-middle" }}>
          {next()}
        </Text>
        <If when={details()?.note}>{text => <>
          <Text class="text-muted-foreground shrink-0" accessible={false} style={numbers}>·</Text>
          <Text testID="update-note" class="text-muted-foreground shrink-0" style={numbers}>{text()}</Text>
        </>}</If>
      </View>
    </>}</If>
    <If when={outcome() === "current" || outcome() === "updated"}>
      <Icon icon={Check} class="text-muted-foreground shrink-0" size={shellLayout.iconSize} />
    </If>
  </View>;
}

const actionIcons = { check: RefreshCw, download: Download, restart: RotateCw, install: RotateCw };

function UpdateControl(props: AboutProps & { buttonRef: (node: ViewRef) => void }) {
  const { updates, label } = props;
  const control = shellLayout.compactIconButton;
  const glyph = iconButtonGlyph({ size: "sm" });
  const action = updates.next;
  const busy = updates.busy;
  const activeDownload = () => updates.download();
  const downloading = () => activeDownload() !== null;
  const progress = () => activeDownload()?.progress() ?? null;
  const knownSize = () => activeDownload()?.size != null || progress()?.fraction != null;
  const icon = () => {
    const next = action();
    if (next) return actionIcons[next];
    const current = busy();
    if (current === "download") return Download;
    return current === "restart" || current === "install" ? RotateCw : RefreshCw;
  };
  const name = () => {
    const next = action();
    if (next) return label(updates.buttonLabel(next));
    const title = updates.title();
    return title ? label(title) : "";
  };
  const fraction = () => progress()?.fraction ?? 0;
  const percent = () => percentOf(fraction());
  const progressHint = () => progress()?.fraction == null
    ? progress()?.received ?? ""
    : [percent() + "%", progress()?.received].filter(Boolean).join(" · ");
  const value = () => {
    const text = updates.transferred();
    if (!knownSize()) return { text };
    const now = percent();
    return { min: 0, max: 100, now, text: now + "%" + (text ? " · " + text : "") };
  };
  const buttonTestID = () => {
    const next = action();
    if (downloading()) return "update-progress";
    if (next) return "update-" + next;
    return busy() ? "update-busy" : undefined;
  };
  let lastActivation = -Infinity;
  return <View testID="update-slot" class="items-center justify-center shrink-0" style={control.style}
    tooltip={downloading()
      ? <TooltipContent disabled={!progress()?.received || !knownSize()}>
        <Text style={numbers}>{progressHint()}</Text>
      </TooltipContent>
      : tooltipBubble(name())}>
    <IconButton ref={props.buttonRef} variant="ghost" size="sm" {...control}
      testID={buttonTestID()}
      pending={!!busy() && !downloading()}
      accessibilityLabel={name()}
      role={downloading() ? "progressbar" : undefined}
      accessibilityValue={downloading() ? value() : undefined}
      onPress={() => {
        const next = action();
        if (!next) return;
        const now = performance.now();
        if (now - lastActivation < DOUBLE_CLICK_MS) return;
        lastActivation = now;
        void updates.perform(next);
      }}>
      <Icon icon={icon()} size={glyph.size} class="text-muted-foreground" />
    </IconButton>
    <If when={downloading()}>
      <View class="absolute inset-0 items-center justify-center" style={{ pointerEvents: "none" }}>
        <ProgressRing size={control.style.width} fraction={fraction()} stroke={colors.ring} />
      </View>
    </If>
  </View>;
}

export function AboutPanel(props: AboutProps) {
  const { label, updates } = props;
  const project = signal<"idle" | "opening" | "failed">("idle");
  const projectLabel = () => label(project() === "failed" ? "about_project_failed" : "settings_about_repo_button");
  const control = shellLayout.compactIconButton;
  const installing = () => updates.busy() === "install" || updates.busy() === "restart";
  let button: ViewRef | undefined;
  let projectButton: ViewRef | undefined;
  async function openProject() {
    if (project() === "opening") return;
    project.set("opening");
    try {
      const result = await openUrl(Brand.repository());
      project.set(result.opened ? "idle" : "failed");
    } catch { project.set("failed"); }
  }
  return <Panel name={label("tray_about")} width={panelLayout.width} close={props.close} locked={installing()}
    style={isDark() ? undefined : { borderColor: colors.border }}
    onOpen={() => {
      const next = updates.next();
      if (next === "install" || next === "restart" || updates.busy()) projectButton?.focus();
      else button?.focus();
    }}>
    <View testID="about" class="flex-row items-center gap-3" style={{ padding: panelLayout.padding }}>
      <Image src={appIcon} testID="about-icon" style={{ width: 40, height: 40, flexShrink: 0 }} />
      <View class="flex-1 min-w-0 gap-1">
        <View class="flex-row items-center gap-1">
          <Wordmark large />
          <IconButton ref={node => { projectButton = node; }} testID="about-project" variant="ghost" size="sm" {...control}
            icon={project() === "failed" ? CircleAlert : ArrowUpRight}
            class={project() === "failed" ? "text-destructive" : undefined}
            accessibilityLabel={projectLabel()} tooltip={tooltipBubble(projectLabel())}
            disabled={project() === "opening" || installing()} onPress={openProject} />
        </View>
        <VersionLine {...props} />
      </View>
      <UpdateControl {...props} buttonRef={node => { button = node; }} />
    </View>
  </Panel>;
}
