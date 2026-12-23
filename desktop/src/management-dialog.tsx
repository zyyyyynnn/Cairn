import { cleanup, computed, createAnimatedValue, fontScale, List, OffscreenCanvas, signal, split, Text, View, windowSize, type InputRef, type JSX, type ListRef, type ViewStyle } from "nsh";
import { Checkbox, type InputProps } from "nsh/base";
import { IndexClient, Locale, Shell, type JournalEntry, type JournalPage, type Source } from "cairn-native";
import { createToasts, Toaster } from "../components/ui/toast";
import { Icon } from "nsh-icon";
import { Check, FolderOpen, ListFilter, Plus, RefreshCw, Search, Trash2 } from "../lib/icons";
import { IconButton, Button } from "../components/ui/button";
import { alpha, colors, feedback } from "../lib/ui/theme";
import { createRejectShake } from "../lib/ui/motion";
import { Panel } from "../components/panel";
import { Scrollbar } from "../components/ui/scrollbar";
import { ToolbarInput, toolbarSecondaryInk } from "../components/toolbar-input";
import { Menu, MenuContent, MenuRadioItem, MenuTrigger } from "../components/ui/menu";
import type { Label, Management } from "./window-chrome";
import { createScrollHints, tooltipBubble } from "../components/ui/tooltip";
import { shellLayout } from "../lib/shell-layout";

const dialogLayout = {
  folderWidth: 496, toolbarHeight: 36, footerHeight: 32,
  emptyHeight: 44, folderRowHeight: 40, folderFade: 14,
  visibleRows: 6, listInset: 8, rowInset: 6,
  surface: { borderWidth: 0 },
  primaryText: { fontSize: 13, lineHeight: 18 },
  secondaryText: { fontSize: 12, lineHeight: 16 },
} as const;
const journalLayout = {
  width: 560, rowHeight: 32, fade: 12, columnGap: 12,
  searchSize: 15, timeWidth: 68, minKindWidth: 52,
} as const;
const divider = () => alpha(colors.foreground, 0.065);
const toolbarGap = 6;
const contentInsets = {
  paddingLeft: shellLayout.contentInset + shellLayout.iconSize + toolbarGap,
  paddingRight: shellLayout.contentInset,
};
const rowInsets = {
  marginHorizontal: dialogLayout.rowInset,
  paddingLeft: contentInsets.paddingLeft - dialogLayout.rowInset,
  paddingRight: contentInsets.paddingRight - dialogLayout.rowInset,
  borderRadius: shellLayout.panelRadius,
};
const pathText = { fontSize: shellLayout.labelSize, lineHeight: 18, numberOfLines: 1, textOverflow: "ellipsis-middle" } as const;
const pathInk = () => alpha(colors.foreground, 0.88);

function ManagementToolbar(props: Omit<InputProps, "children"> & {
  leading: JSX.Element; children?: JSX.Element; invalid?: boolean; shake?: ViewStyle | null;
}) {
  const [own, input] = split(props, ["leading", "children", "invalid", "shake"]);
  return <View class="flex-row items-center border-b"
    style={[{ height: dialogLayout.toolbarHeight, paddingRight: contentInsets.paddingRight,
      borderBottomColor: own.invalid ? colors.destructive : divider() }, own.shake ?? null]}>
    <View class="shrink-0 items-center justify-center"
      style={{ width: contentInsets.paddingLeft, paddingLeft: shellLayout.contentInset - toolbarGap }}>{own.leading}</View>
    <ToolbarInput {...input} autoFocus accessibilityState={{ invalid: !!own.invalid }} />
    <View class="shrink-0 flex-row items-center" style={{ marginLeft: toolbarGap, gap: toolbarGap }}>{own.children}</View>
  </View>;
}

function operation() {
  const state = signal<"idle" | "pending" | "closed">("idle");
  const error = signal("");
  cleanup(() => state.set("closed"));
  async function run<T>(request: () => Promise<T>, apply: (value: T) => void) {
    if (state() !== "idle") return false;
    state.set("pending");
    error.set("");
    try {
      const value = await request();
      if (state() !== "pending") return false;
      apply(value);
      return true;
    } catch (reason) {
      if (state() === "pending") error.set(reason instanceof Error ? reason.message : String(reason));
      return false;
    } finally {
      if (state() === "pending") state.set("idle");
    }
  }
  return { run, error, busy: () => state() !== "idle" };
}

type ManagementClient = Pick<IndexClient, "sources" | "addFolder" | "removeFolder" | "rescan" | "journal" | "setJournalEnabled">;
type DialogProps = {
  label: Label; language: string; close: () => void; client: ManagementClient;
  sources: Source[]; updateSources: (sources: Source[]) => void;
};

function ManagementStatus(props: { kind: Management; error: string; message: string; children?: JSX.Element }) {
  return <View testID={props.kind + "-status"} class="flex-row items-center gap-2 py-1"
    style={{ ...contentInsets, minHeight: dialogLayout.emptyHeight }}>
    <Text testID={props.kind + "-empty"} accessibilityLiveRegion="polite" style={dialogLayout.primaryText}
      class={props.error ? "flex-1 min-w-0 text-destructive" : "flex-1 min-w-0 text-muted-foreground"}>
      {props.error || props.message}
    </Text>
    {props.children}
  </View>;
}

function ManagementList<T>(props: {
  testID: string; each: readonly T[]; rowHeight: number; fade: number;
  hints: ReturnType<typeof createScrollHints>; children: (item: () => T) => JSX.Element;
}) {
  let list: ListRef | undefined;
  const offset = createAnimatedValue(0);
  const overflow = computed(() => Math.max(0, props.each.length - dialogLayout.visibleRows) * props.rowHeight);
  const top = offset.interpolate({ inputRange: [0, props.rowHeight], outputRange: [0, 1] });
  const bottom = computed(() => offset.interpolate({
    inputRange: [overflow() - props.rowHeight, overflow()], outputRange: [1, 0],
  }));
  const edge = { left: dialogLayout.rowInset, right: dialogLayout.rowInset, height: props.fade, pointerEvents: "none" } as const;
  return <View style={{ marginVertical: dialogLayout.listInset }}>
    <List ref={node => { list = node; }} testID={props.testID} each={props.each} scrollbar={false} scrollValue={offset}
      estimatedItemSize={props.rowHeight} style={{ height: listHeight(props.each.length, props.rowHeight) }}
      onScroll={props.hints.onScroll} onMouseMove={props.hints.onMouseMove}>
      {props.children}
    </List>
    <If when={overflow() > 0}>
      <View accessible={false} class="absolute top-0 bg-popover" style={{ ...edge, transformOrigin: "50% 0%",
        transform: [{ scaleY: top }], maskImage: "linear-gradient(to bottom, black, transparent)" }} />
      <View accessible={false} class="absolute bottom-0 bg-popover" style={{ ...edge, transformOrigin: "50% 100%",
        transform: [{ scaleY: bottom() }], maskImage: "linear-gradient(to top, black, transparent)" }} />
      <Scrollbar scroll={list} />
    </If>
  </View>;
}

function FolderSources(props: DialogProps) {
  const hints = createScrollHints();
  const { Hint } = hints;
  const draft = signal("");
  const fieldError = signal("");
  const reject = signal(0);
  const shake = createRejectShake(() => reject() || undefined);
  const toasts = createToasts();
  const task = operation();
  const folders = computed(() => props.sources.filter(source => source.kind === "folder"));
  const busyHint = () => task.busy() ? props.label("folder_sources_busy") : undefined;
  let pathField: InputRef | undefined;
  const failField = (message: string) => {
    fieldError.set(message);
    reject.update(count => count + 1);
    pathField?.focus();
  };
  const refresh = () => task.run(() => props.client.sources(), props.updateSources);
  async function rescan(source: Source) {
    const id = "rescan-" + source.id;
    toasts.dismiss(id);
    const started = await task.run(() => props.client.rescan(source.id), accepted => {
      if (!accepted) throw new Error(props.label("toast_rescan_failed_title"));
      toasts.show({ id, kind: "info", title: props.label("toast_rescan_started_title"), description: source.root });
    });
    if (started) await refresh();
  }
  const add = () => {
    const path = draft().trim();
    if (!path) {
      failField(props.label("folder_sources_empty"));
      return;
    }
    fieldError.set("");
    void task.run(() => props.client.addFolder(path), sources => {
      props.updateSources(sources);
      if (draft().trim() === path) draft.set("");
    }).then(ok => {
      if (!ok && task.error()) failField(task.error());
    });
  };
  void refresh();
  const statusError = () => fieldError() || task.error();
  return <Panel name={props.label("settings_source_kind_folder")} width={dialogLayout.folderWidth} close={props.close} style={dialogLayout.surface}>
    <ManagementToolbar testID="folder-path" invalid={!!fieldError()} shake={shake.style()}
        leading={<IconButton {...shellLayout.queryIconButton} testID="folder-picker" size="sm" icon={FolderOpen} accessibilityLabel={props.label("settings_folder_picker_title")}
          accessibilityHint={busyHint()}
          tooltip={tooltipBubble(busyHint() ?? props.label("settings_folder_picker_title"))} disabled={task.busy()}
          onPress={() => void task.run(() => Shell.pickFolder(props.label("settings_folder_picker_title")), path => { if (path) { draft.set(path); fieldError.set(""); } })} />}
        accessibilityLabel={props.label("folder_sources_path_label")} placeholder={props.label("folder_sources_path_label")}
        accessibilityDescription={fieldError() || undefined}
        ref={node => { pathField = node; }}
        value={draft()} onChange={event => { draft.set(event.value); if (fieldError()) fieldError.set(""); }} onSubmit={add}>
      <IconButton testID="folder-add" size="sm" icon={Plus} accessibilityLabel={props.label("folder_sources_add")}
        accessibilityHint={busyHint()}
        tooltip={tooltipBubble(busyHint() ?? props.label("settings_add_folder_source"))} onPress={add}
        disabled={task.busy()} />
    </ManagementToolbar>
    <If when={folders().length > 0}>
      <ManagementList testID="folder-list" each={folders()} hints={hints}
        rowHeight={dialogLayout.folderRowHeight} fade={dialogLayout.folderFade}>
        {item => <View testID={"folder-source-" + item().id} style={{ height: dialogLayout.folderRowHeight, paddingVertical: 1 }}>
          <View class="flex-1 flex-row items-center" style={{ ...rowInsets, gap: toolbarGap }} hoverStyle={feedback.hoverStyle()}>
            <View class="flex-1 min-w-0" tooltip={<Hint>{item().root}</Hint>}>
              <Text style={{ ...pathText, color: pathInk() }}>{item().root}</Text>
              <Text style={{ ...dialogLayout.secondaryText, color: toolbarSecondaryInk(), fontVariant: ["tabular-nums"] }}>
                {props.label("source_state_" + item().state)} · {item().count}
              </Text>
            </View>
            <IconButton testID={"rescan-" + item().id} icon={RefreshCw} size="sm" disabled={task.busy()}
              accessibilityLabel={props.label("folder_sources_rescan")} accessibilityHint={busyHint()}
              tooltip={<Hint>{busyHint() ?? props.label("folder_sources_rescan")}</Hint>}
              onPress={() => void rescan(item())} />
            <IconButton testID={"remove-" + item().id} icon={Trash2} size="sm" disabled={task.busy()}
              accessibilityLabel={props.label("folder_sources_remove")} accessibilityHint={busyHint()}
              tooltip={<Hint>{busyHint() ?? props.label("folder_sources_remove")}</Hint>}
              onPress={() => void task.run(() => props.client.removeFolder(item().root), props.updateSources)} />
          </View>
        </View>}
      </ManagementList>
    </If>
    <If when={!folders().length || !!statusError()}>
      <ManagementStatus kind="folders" error={statusError()} message={task.busy() ? "" : props.label("folder_sources_empty")}>
        <If when={task.error() && !fieldError()}><Button size="sm" variant="ghost" onPress={() => void refresh()}>{props.label("status_refresh")}</Button></If>
      </ManagementStatus>
    </If>
    <Toaster queue={toasts} dismissLabel={props.label("toast_dismiss")} blocked />
  </Panel>;
}

const kinds = ["all", "created", "modified", "renamed", "deleted", "attribute_changed", "overflow_rescan"];

type MeasureText = (text: string) => number;

function shortenPrefix(prefix: string, tail: string, width: number, measure: MeasureText) {
  const letters = Array.from(prefix);
  const suffix = (start: number) => "…" + letters.slice(start).join("") + tail;
  let start = 1;
  let end = letters.length;
  while (start < end) {
    const middle = Math.floor((start + end) / 2);
    if (measure(suffix(middle)) <= width) end = middle;
    else start = middle + 1;
  }
  return suffix(start);
}

function renameLabels(before: string, after: string, width: number, measure: MeasureText) {
  let directory = 0;
  let common = 0;
  for (const char of before) {
    if (!after.startsWith(char, common)) break;
    common += char.length;
    if (char === "\\" || char === "/") directory = common;
  }
  const prefix = before.slice(directory, common);
  const from = before.slice(directory);
  const to = after.slice(directory);
  const fromWidth = measure(from);
  const toWidth = measure(to);
  const space = width - measure("→") - 2 * toolbarGap;
  const fromLimit = Math.max(space / 2, space - toWidth);
  const toLimit = Math.max(space / 2, space - fromWidth);
  return {
    before: {
      text: prefix && fromWidth > fromLimit ? shortenPrefix(prefix, before.slice(common), fromLimit, measure) : from,
      style: { ...pathText, maxWidth: fromLimit },
    },
    after: {
      text: prefix && toWidth > toLimit ? shortenPrefix(prefix, after.slice(common), toLimit, measure) : to,
      style: { ...pathText, maxWidth: toLimit },
    },
  };
}

function RenamePath(props: { before: string; after: string; measure: MeasureText }) {
  const width = signal(0);
  const names = computed(() => width() > 0 ? renameLabels(props.before, props.after, width(), props.measure) : null);
  return <View class="flex-1 min-w-0 flex-row items-center" style={{ gap: toolbarGap, height: pathText.lineHeight }}
    onLayout={({ bounds }) => width.set(bounds.size.width)}>
    <If when={names()}>{pair => <>
      <Text class="text-muted-foreground" style={pair().before.style}>{pair().before.text}</Text>
      <Text class="text-muted-foreground" style={pathText}>→</Text>
      <Text style={{ ...pair().after.style, color: pathInk() }}>{pair().after.text}</Text>
    </>}</If>
  </View>;
}

function listHeight(count: number, rowHeight: number) {
  return Math.min(count, dialogLayout.visibleRows) * rowHeight;
}

function journalTop(count: number) {
  const body = count ? listHeight(count, journalLayout.rowHeight) + 2 * dialogLayout.listInset : dialogLayout.emptyHeight;
  return (windowSize().height - dialogLayout.toolbarHeight - body - dialogLayout.footerHeight) / 2;
}

function journalTime(timestamp: string) {
  const now = new Date();
  const year = String(now.getFullYear());
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  if (timestamp.startsWith(year + "." + month + "." + day + " ")) return timestamp.slice(11);
  if (timestamp.startsWith(year + ".")) return timestamp.slice(5);
  return timestamp.slice(0, 10);
}

function JournalRow(props: {
  entry: JournalEntry; kind: string; kindWidth: number; measure: MeasureText;
  hints: ReturnType<typeof createScrollHints>;
}) {
  const { Hint, keyboard, pointer } = props.hints;
  const overTime = signal(false);
  const timeOnly = () => pointer() && overTime() && !!props.entry.timestamp;
  const before = () => props.entry.oldPath === props.entry.path ? null : props.entry.oldPath;
  const label = () => [props.kind, before() ? before() + " → " + props.entry.path : props.entry.path, props.entry.timestamp].filter(Boolean).join(" · ");
  return <View testID={"journal-entry-" + props.entry.seq} style={{ height: journalLayout.rowHeight, paddingVertical: 1 }}>
    <View class="flex-1 flex-row items-center" style={{ ...rowInsets, gap: journalLayout.columnGap }} focusable accessibilityLabel={label()}
      hoverStyle={pointer() ? feedback.hoverStyle() : null} focusVisibleStyle={keyboard() ? feedback.focusRing() : null}
      tooltip={<Hint align={timeOnly() ? "end" : "start"} collisionPadding={8}>
        <View class="gap-1" style={{ maxWidth: journalLayout.width }}>
          <If when={!timeOnly()}>
            <If when={before()}>{old => <Text class="text-muted-foreground" style={dialogLayout.secondaryText}>{old()}</Text>}</If>
            <Text class="text-foreground" style={dialogLayout.secondaryText}>{(before() ? "→ " : "") + props.entry.path}</Text>
          </If>
          <If when={(keyboard() || timeOnly()) && props.entry.timestamp}>
            <Text class={timeOnly() ? "text-foreground" : "text-muted-foreground"} style={dialogLayout.secondaryText}>{props.entry.timestamp}</Text>
          </If>
        </View>
      </Hint>}>
      <If when={before()} else={<Text class="flex-1 min-w-0" style={{ ...pathText, color: pathInk() }}>{props.entry.path}</Text>}>
        {old => <RenamePath before={old()} after={props.entry.path} measure={props.measure} />}
      </If>
      <Text class="shrink-0" style={{ ...dialogLayout.secondaryText, color: toolbarSecondaryInk(), width: props.kindWidth }}>{props.kind}</Text>
      <Text testID={"journal-time-" + props.entry.seq} class="shrink-0" accessibilityLabel={props.entry.timestamp}
        onMouseEnter={() => overTime.set(true)} onMouseLeave={() => overTime.set(false)}
        style={{ ...dialogLayout.secondaryText, width: journalLayout.timeWidth, color: toolbarSecondaryInk(), textAlign: "right", fontVariant: ["tabular-nums"] }}>
        {journalTime(props.entry.timestamp)}
      </Text>
    </View>
  </View>;
}

function IndexJournal(props: DialogProps) {
  const hints = createScrollHints();
  const task = operation();
  const page = signal<JournalPage | null>(null);
  const keyword = signal("");
  const kind = signal("all");
  const measure = computed(() => {
    const context = new OffscreenCanvas(1, 1).getContext("2d");
    context.font = `${pathText.fontSize * fontScale()}px system-ui`;
    return (text: string) => context.measureText(text).width;
  });
  const kindName = (key: string) => props.label(key === "all" ? "settings_journal_filter_all" : "journal_kind_" + key);
  const kindLabel = () => props.label("journal_dialog_col_kind") + " · " + kindName(kind());
  const kindWidth = computed(() => Math.max(journalLayout.minKindWidth, ...kinds.slice(1).map(key => Math.ceil(measure()(kindName(key))))));
  const emptyMessage = () => {
    const data = page();
    if (!data) return "";
    if (data.entries.length) return props.label("settings_journal_no_match");
    return props.label(data.status.enabled ? "journal_dialog_empty" : "journal_dialog_empty_off");
  };
  const entries = computed(() => {
    const needle = keyword().trim().toLowerCase();
    return (page()?.entries ?? []).filter(entry => (kind() === "all" || entry.kind === kind()) &&
      (!needle || [entry.path, entry.oldPath ?? "", kindName(entry.kind)].some(text => text.toLowerCase().includes(needle))));
  });
  const refresh = () => task.run(() => props.client.journal(page()?.status.newest), value => page.set(value));
  const recording = () => page()?.status.enabled ?? false;
  const setRecording = (enabled: boolean) => task.run(async () => {
    const status = await props.client.setJournalEnabled(enabled);
    return props.client.journal(status.newest);
  }, value => page.set(value));
  void refresh();
  return <Panel name={props.label("journal_dialog_title")} width={journalLayout.width} close={props.close}
    style={dialogLayout.surface}
    boxStyle={{ marginTop: journalTop(page()?.entries.length ?? dialogLayout.visibleRows) }}>
    <ManagementToolbar testID="journal-filter" value={keyword()}
        leading={<Icon testID="journal-filter-icon" icon={Search} size={journalLayout.searchSize} strokeWidth={1.7} class="shrink-0 text-muted-foreground" />}
        accessibilityLabel={props.label("settings_journal_keyword_label")} placeholder={props.label("settings_journal_keyword_label")}
        onChange={event => keyword.set(event.value)}>
      <Menu><MenuTrigger variant="ghost">
        <If when={kind() === "all"} else={
          <Button testID="journal-kind-trigger" size="sm" variant="ghost" icon={ListFilter} accessibilityLabel={kindLabel()}>{kindName(kind())}</Button>
        }>
          <IconButton testID="journal-kind-trigger" size="sm" icon={ListFilter} accessibilityLabel={kindLabel()} tooltip={tooltipBubble(kindLabel())} />
        </If>
      </MenuTrigger>
        <MenuContent collisionPadding={8}><Each of={kinds}>{key =>
          <MenuRadioItem testID={"journal-kind-" + key()} value={key()} checked={kind() === key()} onSelect={() => kind.set(key())}>{kindName(key())}</MenuRadioItem>
        }</Each></MenuContent></Menu>
      <IconButton size="sm" icon={RefreshCw} accessibilityLabel={props.label("journal_dialog_refresh")}
        accessibilityHint={task.busy() ? props.label("journal_dialog_busy") : undefined}
        tooltip={tooltipBubble(task.busy() ? props.label("journal_dialog_busy") : props.label("journal_dialog_refresh"))} disabled={task.busy()} onPress={() => void refresh()} />
    </ManagementToolbar>
    <If when={entries().length > 0}>
      <ManagementList testID="journal-list" each={entries()} hints={hints}
        rowHeight={journalLayout.rowHeight} fade={journalLayout.fade}>
        {entry => <JournalRow entry={entry()} kind={kindName(entry().kind)} kindWidth={kindWidth()} measure={measure()} hints={hints} />}
      </ManagementList>
    </If>
    <If when={!entries().length || !!task.error()}>
      <ManagementStatus kind="journal" error={task.error()} message={emptyMessage()} />
    </If>
    <View class="flex-row items-center pr-3 border-t" style={{ borderTopColor: divider(), height: dialogLayout.footerHeight, paddingLeft: shellLayout.contentInset - toolbarGap }}>
      <Checkbox testID="journal-record" checked={recording()} disabled={task.busy() || !page()}
        onChange={({ checked }) => void setRecording(checked)}
        class="flex-row items-center rounded disabled:opacity-50"
        style={{ height: shellLayout.rowHeight, paddingHorizontal: toolbarGap, gap: toolbarGap }}
        hoverStyle={feedback.hoverStyle()} focusVisibleStyle={feedback.focusRing()} activeStyle={feedback.press("ghost").activeStyle}
        accessibilityHint={recording() ? props.label("journal_dialog_disable_hint") : undefined}
        tooltip={recording() ? tooltipBubble(props.label("journal_dialog_disable_hint")) : undefined}
        indicatorClass="items-center justify-center rounded border border-ring"
        indicatorStyle={{ width: shellLayout.iconSize, height: shellLayout.iconSize }}
        indicator={<If when={recording()}><Icon icon={Check} size={12} class="text-muted-foreground" /></If>}>
        <Text testID="journal-record-label" class="text-muted-foreground" style={dialogLayout.secondaryText}>{props.label("journal_dialog_record_toggle")}</Text>
      </Checkbox>
      <View class="flex-1" />
      <If when={page()}>{data => <Text style={{ ...dialogLayout.secondaryText, color: toolbarSecondaryInk(), fontVariant: ["tabular-nums"] }}>
        {Locale.journalSummary(props.language, data().status.count, data().status.size)}
      </Text>}</If>
    </View>
  </Panel>;
}

export function ManagementPanel(props: DialogProps & { which: Management }) {
  return <If when={props.which === "folders"} else={<IndexJournal {...props} />}><FolderSources {...props} /></If>;
}
