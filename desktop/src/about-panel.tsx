import { computed, fontScale, Image, OffscreenCanvas, openUrl, signal, Text, View, type TextStyle, type ViewRef } from "nsh";
import { Brand } from "cairn-native";
import { Icon } from "nsh-icon";
import { ArrowRight, ArrowUpRight, Check, CircleAlert, Download, RefreshCw, RotateCw } from "nsh-icon-lucide";
import { IconButton, iconButtonGlyph, iconButtonLook } from "../components/ui/button";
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

function versionDetails(version: string, width: number, size: string | null | undefined, ready: string | null) {
  const context = new OffscreenCanvas(1, 1).getContext("2d");
  context.font = `${numbers.fontSize * fontScale()}px system-ui`;
  const measure = (text: string) => context.measureText(text).width;
  const available = width - measure(version);
  const fits = (note: string) => measure(note) + measure("·") + 2 * shellLayout.panelInset <= available;
  if (ready) return { note: ready, hint: fits(ready) ? "" : version };
  if (size && fits(size)) return { note: size, hint: "" };
  return { note: null, hint: [available < 0 && version, size].filter(Boolean).join(" · ") };
}

function VersionLine(props: AboutProps) {
  const { label, updates } = props;
  const version = Brand.version();
  const width = signal(0);
  const outcome = () => updates.result()?.outcome;
  const recovery = () => updates.result()?.hint;
  const release = () => updates.download()?.release ?? updates.result();
  const target = () => {
    const active = updates.download();
    if (active) return active.release.size ? active.release.version : null;
    return outcome() === "available" || outcome() === "ready" ? release()?.version : null;
  };
  const details = computed(() => {
    const next = target();
    if (!next || !width()) return null;
    const ready = outcome() === "ready" ? label("update_ready_short") : null;
    return versionDetails(next, width(), release()?.size, ready);
  });
  const hint = () => {
    const message = recovery();
    return message ? label(message) : details()?.hint;
  };
  const status = () => updates.title() ? label(updates.title()) : "";
  const accessibleSummary = () => {
    const report = release();
    const message = recovery();
    return [version, status(), report?.version, updates.transferred() || report?.size, message && label(message)]
      .filter(Boolean).join(" · ");
  };
  const line = () => {
    if (updates.download()) return target() ? version : [status(), updates.transferred()].filter(Boolean).join(" · ");
    if (updates.busy() || recovery() || outcome() === "noReleases") return status();
    if (outcome() === "cancelled") return label("update_install_cancelled");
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

const actionIcons = { check: RefreshCw, download: Download, install: RotateCw };

function UpdateControl(props: AboutProps & { buttonRef: (node: ViewRef) => void }) {
  const { updates, label } = props;
  const look = iconButtonLook({ size: "sm" });
  const glyph = iconButtonGlyph({ size: "sm" });
  const control = shellLayout.compactIconButton;
  const action = updates.next;
  const name = () => {
    const next = action();
    return next ? label(updates.buttonLabel(next)) : "";
  };
  const fraction = () => updates.download()?.progress()?.fraction ?? 0;
  const percent = () => Math.floor(fraction() * 100);
  const progressHint = () => [percent() + "%", updates.download()?.progress()?.received].filter(Boolean).join(" · ");
  const value = () => {
    const text = updates.transferred();
    if (!updates.download()?.release.size) return { text };
    const now = percent();
    return { min: 0, max: 100, now, text: now + "%" + (text ? " · " + text : "") };
  };
  return <>
    <View ref={props.buttonRef} role="button" disabled={!action()} testID={action() ? "update-" + action() : undefined}
      accessibilityLabel={name()} tooltip={tooltipBubble(name())}
      class={look.class} style={[look.style, control.style, action() ? null : { display: "none" }]}
      hitSlop={control.hitSlop} hoverStyle={look.hoverStyle} activeStyle={look.activeStyle}
      focusVisibleStyle={look.focusVisibleStyle}
      onPress={event => {
        const next = action();
        if (next && event.clickCount <= 1) void updates.perform(next);
      }}>
      <If when={action()}>{next =>
        <Icon icon={actionIcons[next()]} size={glyph.size} class="text-muted-foreground" />
      }</If>
    </View>
    <If when={updates.download()}>
      <View testID="update-progress" role="progressbar" accessibilityLabel={label("update_downloading")}
        accessibilityValue={value()} tooltip={<TooltipContent disabled={!updates.download()?.release.size}>
          <Text style={numbers}>{progressHint()}</Text>
        </TooltipContent>}
        class="items-center justify-center shrink-0" style={control.style}>
        <Icon icon={Download} size={glyph.size} class="text-muted-foreground" />
        <ProgressRing size={control.style.width} fraction={fraction()} stroke={colors.ring} />
      </View>
    </If>
  </>;
}

export function AboutPanel(props: AboutProps) {
  const { label, updates } = props;
  const project = signal<"idle" | "opening" | "failed">("idle");
  const projectLabel = () => label(project() === "failed" ? "about_project_failed" : "settings_about_repo_button");
  const control = shellLayout.compactIconButton;
  const installing = () => updates.busy() === "install";
  let button: ViewRef | undefined;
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
    onOpen={() => { if (updates.next() !== "install") button?.focus(); }}>
    <View testID="about" class="flex-row items-center gap-3" style={{ padding: panelLayout.padding }}>
      <Image src={appIcon} testID="about-icon" style={{ width: 40, height: 40, flexShrink: 0 }} />
      <View class="flex-1 min-w-0 gap-1">
        <View class="flex-row items-center gap-1">
          <Wordmark large />
          <IconButton testID="about-project" variant="ghost" size="sm" {...control}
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
