import { appInfo, batch, cleanup, computed, effect, keymap, mount, signal, untracked, Text, View, windowSize, type InputRef, type ViewRef } from "nsh";
import { Application, currentWindow, Menu as DesktopMenu, Window } from "nsh/desktop";
import { Button as ToggleButton } from "nsh/base";
import { IndexClient, Locale, UpdateClient, type Source } from "cairn-native";
import { AppWindow, FileArchive, FileAudio, FileImage, FileText, FileVideo, Folder, LayoutGrid, Recycle, RefreshCw, X } from "./lib/icons";
import { IconButton } from "./components/ui/button";
import { ShortcutHint } from "./components/shortcut-hint";
import { ToolbarInput } from "./components/toolbar-input";
import { createToasts, Toaster } from "./components/ui/toast";
import { tooltipBubble } from "./components/ui/tooltip";
import { colors, feedback } from "./lib/ui/theme";
import { LocationButton } from "./components/location-button";
import { SourceScopeMenu } from "./src/source-scope-menu";
import { categories, SearchTab, type MatchFlag, type TabSnapshot } from "./src/search-tab";
import { ConfirmationPanel, type Confirmation } from "./components/panel";
import { ManagementPanel } from "./src/management-dialog";
import { createTableModes, ResultsTable } from "./src/results-table";
import { ResultColumns } from "./src/result-columns";
import { WindowChrome, type SettingsPanel } from "./src/window-chrome";
import { createTabStrip } from "./src/document-tabs";
import { createSearchInputMode } from "./src/search-input-mode";
import { AboutPanel } from "./src/about-panel";
import { createUpdates, nshUpdater } from "./src/updates";
import { windowPreferences, type WindowPreferences } from "./src/preferences";
import { createDesktop } from "./src/desktop";
import { bindLiveIndex } from "./src/live-index";
import { createIndexSettings } from "./src/index-settings";
import { searchMetrics, shellLayout } from "./lib/shell-layout";
import { Scrollbar } from "./components/ui/scrollbar";
import { sidebarMotion } from "./lib/shell-motion";

Scrollbar.setTheme();

const categoryIcons = { all: LayoutGrid, doc: FileText, image: FileImage, audio: FileAudio,
  video: FileVideo, zip: FileArchive, exe: AppWindow, folder: Folder };
const switches: { flag: MatchFlag; key: string; text: string; shortcut?: string }[] = [
  { flag: "caseSensitive", key: "case", text: "Aa", shortcut: "Ctrl+I" }, { flag: "wholeWords", key: "whole_word", text: "ab", shortcut: "Ctrl+B" },
  { flag: "matchPath", key: "match_path", text: "/", shortcut: "Ctrl+U" }, { flag: "regex", key: "regex", text: ".*", shortcut: "Ctrl+R" },
  { flag: "pinyin", key: "pinyin", text: "" },
];

function SearchWindow(preferences: WindowPreferences, desktop: ReturnType<typeof createDesktop>) {
  const launch = desktop.opening()!;
  const { label, locale } = preferences;
  const metrics = computed(() => searchMetrics(preferences.zoom()));
  const win = currentWindow();
  const visible = computed(() => win.state()?.visible !== false);
  const first = new SearchTab(undefined, preferences, launch.query ?? undefined);
  const tabs = signal([first]);
  const active = signal(first);
  const toasts = createToasts();
  const brandMenu = signal(launch.settings);
  const index = new IndexClient();
  const indexSettings = createIndexSettings(index, brandMenu, label,
    title => toasts.show({ id: "index-settings", kind: "error", title }));
  const closed: { id: string; position: number; saved: TabSnapshot }[] = [];
  effect(() => {
    const tab = active();
    const search = preferences.search();
    const hidden = preferences.table().hidden;
    const indexRevision = indexSettings.revision();
    untracked(() => tab.syncPreferences(search, hidden, indexRevision));
  });
  const sidebar = signal(!launch.collapsed);
  const rail = sidebarMotion(sidebar);
  const input = createSearchInputMode();
  const sourceMenu = signal(false);
  const panelWidth = () => windowSize().width - rail().panelLeft - shellLayout.panelInset;
  const tabStrip = createTabStrip({ tabs: () => tabs(), active: () => active(), sidebar: () => sidebar() });
  const layouts = { index: new ResultColumns(true, preferences), bin: new ResultColumns() };
  const tableKey = computed(() => {
    const tab = active();
    return tab.id + "/" + (tab.location().category === "bin" ? "bin" : "index") + "/" + locale();
  });
  const tableAwaiting = computed(() => active().awaitingViewport());
  const tableModes = createTableModes(() => tableKey() + "/" + tableAwaiting());
  const panel = signal<{ content: SettingsPanel | Confirmation; origin?: ViewRef } | null>(null);
  const dialog = () => panel()?.content;
  function showDialog(content: SettingsPanel | Confirmation, origin?: ViewRef) {
    panel.set({ content, origin });
  }
  function closeDialog() {
    const origin = panel()?.origin;
    panel.set(null);
    origin?.focus();
  }
  const management = () => {
    const value = dialog();
    return value === "folders" || value === "journal" ? value : null;
  };
  const confirmation = () => {
    const value = dialog();
    return typeof value === "object" ? value : null;
  };
  const sources = signal<Source[]>([]);
  let searchInput: InputRef | undefined;
  let mounted = true;

  function updateSources(items: Source[]) {
    if (!mounted || !visible()) return;
    sources.set(items);
    for (const tab of tabs()) {
      const scoped = tab.location().source;
      if (scoped != null && !items.some(source => source.id === scoped)) tab.navigate({ source: null });
    }
  }
  function refreshSources() {
    void index.sources().then(updateSources).catch(reason => { if (mounted) active().error.set(String(reason)); });
  }
  function add(position = tabs().length, initial?: TabSnapshot | string) {
    const tab = new SearchTab(undefined, preferences, initial);
    const next = tabs().slice();
    next.splice(position, 0, tab);
    batch(() => { tabs.set(next); active.set(tab); });
    tab.reload();
    searchInput?.focus();
  }
  function reopen(id: string) {
    const index = closed.findIndex(item => item.id === id);
    if (index < 0) return;
    const [item] = closed.splice(index, 1);
    add(item.position, item.saved);
  }
  function close(id: string) {
    const position = tabs().findIndex(tab => tab.id === id);
    if (position < 0) return;
    const old = tabs()[position];
    const remaining = tabs().filter(tab => tab !== old);
    const replacement = remaining.length ? undefined : new SearchTab(undefined, preferences);
    if (replacement) remaining.push(replacement);
    const description = old.location().text.trim() || label(old.categoryLabel());
    closed.push({ id, position, saved: old.snapshot() });
    if (closed.length > 10) toasts.dismiss(closed.shift()!.id);
    batch(() => { tabs.set(remaining); if (active() === old) active.set(remaining[Math.min(position, remaining.length - 1)]); });
    old.close();
    replacement?.reload();
    searchInput?.focus();
    toasts.show({ id, kind: "info", title: label("tab_closed"), description,
      action: { label: label("tab_reopen"), run: () => reopen(id) } });
  }
  function activate(id: string) {
    const tab = tabs().find(item => item.id === id);
    if (tab) { active.set(tab); searchInput?.focus(); }
  }
  function cycle(direction: number) {
    const items = tabs();
    activate(items[(items.indexOf(active()) + direction + items.length) % items.length].id);
  }
  function toggleSidebar() {
    sidebar.set(!sidebar());
    searchInput?.focus();
  }
  function toggleMatch(flag: MatchFlag) {
    active().toggle(flag);
    searchInput?.focus();
  }
  function focusSearch() {
    active().clearSelection();
    searchInput?.focus();
    searchInput?.setSelection(0, active().location().text.length);
  }
  function showSettings() {
    active().clearSelection();
    brandMenu.set(true);
  }
  function cycleCategory() {
    const current = active().location().category;
    const index = current === "bin" ? -1 : categories.indexOf(current);
    active().navigate({ category: categories[(index + 1) % categories.length] });
  }
  const inBin = () => active().location().category === "bin";
  const searchBlocked = () => dialog() != null || brandMenu() || sourceMenu() || input.composing();
  const suspended = () => searchBlocked() || tableModes.busy();
  const shortcuts: [string, () => void][] = [
    ["ctrl+t", () => add()], ["ctrl+w", () => close(active().id)], ["ctrl+tab", () => cycle(1)], ["ctrl+\\", toggleSidebar],
    ["ctrl+shift+t", () => {
      const last = closed.at(-1);
      if (last) { toasts.dismiss(last.id); reopen(last.id); }
    }],
    ["ctrl+shift+tab", () => cycle(-1)], ["ctrl+f", focusSearch], ["alt+d", focusSearch], ["f3", focusSearch],
    ["ctrl+,", showSettings], ["alt+,", showSettings], ["alt+p", cycleCategory],
    ["alt+left", () => active().back()], ["alt+right", () => active().forward()],
    ["ctrl+plus", () => preferences.zoomBy(1)], ["ctrl+shift+plus", () => preferences.zoomBy(1)],
    ["ctrl+minus", () => preferences.zoomBy(-1)], ["ctrl+shift+minus", () => preferences.zoomBy(-1)],
    ["ctrl+0", () => preferences.zoomBy(0)],
  ];
  for (const item of switches) if (item.shortcut) shortcuts.push([item.shortcut, () => {
    if (!inBin() || item.flag === "caseSensitive") toggleMatch(item.flag);
  }]);
  const sorts = ["name", "path", "size", "modified", "created", "ext"] as const;
  sorts.forEach((column, index) => shortcuts.push(["ctrl+" + (index + 1), () => {
    if (inBin() && (column === "created" || column === "ext")) return;
    if (!inBin() && column !== "ext" && layouts.index.hidden().includes(column)) layouts.index.toggle(column);
    active().order(column);
  }]));
  effect(() => {
    if (suspended()) return;
    cleanup(keymap.bind(Object.fromEntries(shortcuts), { when: "always" }));
  });
  effect(() => {
    if (suspended() || toasts.shown().some(entry => entry.status !== "ending")) return;
    cleanup(keymap.bind("escape", () => {
      if (active().escape() === "hide") win.hide();
      else searchInput?.focus();
    }, { when: "always" }));
  });
  const updateClient = new UpdateClient();
  const updates = createUpdates(nshUpdater(updateClient), {
    quit: () => Application.quit(),
    error: message => preferences.error.set(message),
    finished: status => {
      if (!mounted || dialog() === "about") return;
      toasts.show({ id: "update", kind: status.hint ? "error" : "info", title: label(status.title),
        description: status.hint ? label(status.hint) : status.version ?? undefined,
        action: status.next === "check" ? undefined : { label: label("update_view"), run: () => showDialog("about") } });
    },
  }, { locale: () => locale() });
  if (!appInfo().development) void UpdateClient.startup()
    .then(report => { updates.startup(report); return updates.checkSilently(); })
    .catch(reason => preferences.error.set(String(reason)));
  cleanup(() => updateClient.dispose());
  desktop.attach({
    launch(plan) {
      if (plan.collapsed) sidebar.set(false);
      if (plan.query != null) add(tabs().length, plan.query);
      if (plan.settings) showSettings();
    },
    hotkeyUnavailable: () => toasts.show({ id: "hotkey", kind: "warning",
      title: label("hotkey_unavailable_title"), description: label("hotkey_unavailable_message") }),
    modal: suspended, search: focusSearch, settings: showSettings,
    journal: () => showDialog("journal"),
    updateLabel: updates.trayLabel,
    update: () => {
      showDialog("about");
      if (updates.next() === "check") void updates.perform("check");
    },
  });
  effect(() => {
    if (visible()) {
      const tab = active();
      untracked(() => { void tab.resume(); });
      return;
    }
    untracked(() => {
      panel.set(null);
      brandMenu.set(false);
      sourceMenu.set(false);
      toasts.dismissAll();
      for (const tab of tabs()) tab.suspend();
      index.release();
    });
  });
  const livePaused = bindLiveIndex(index, active, visible, suspended, (drive, issue) => {
    toasts.show({ id: "volume-" + drive, kind: issue === "snapshot" ? "info" : "error",
      title: Locale.volumeTitle(locale(), drive, issue), description: label("volume_" + issue + "_body") });
  });
  first.reload();
  cleanup(() => { mounted = false; for (const tab of tabs()) tab.close(); index.dispose(); });
  const tables = computed(() => {
    const tab = active();
    const kind = tab.location().category === "bin" ? "bin" : "index";
    const language = locale();
    return [{ key: tab.id + "/" + kind + "/" + language, tab, layout: layouts[kind], language }];
  });
  const count = computed(() => active().rows()?.current().length);
  return <View testID="search-window" class="flex-1 bg-background" onTouchStart={() => active().clearSelection()}>
    <WindowChrome tabs={tabs()} active={active()} label={label} strip={tabStrip} toggleSidebar={toggleSidebar}
      menuOpen={brandMenu()} setMenuOpen={open => brandMenu.set(open)} indexSettings={indexSettings}
      preferences={preferences} manage={showDialog}
      add={() => add()} close={close} activate={activate} />
    <View class="flex-1 flex-row min-h-0">
      <View testID="sidebar-seat" accessibilityElementsHidden={!sidebar()}
        importantForAccessibility={sidebar() ? "auto" : "no-hide-descendants"}
        style={{ width: rail().width, marginRight: rail().gap, overflow: "hidden", flexShrink: 0,
          pointerEvents: sidebar() ? "auto" : "none" }}>
      <View class="gap-1 px-1 py-2" style={{ width: shellLayout.sidebarWidth, opacity: rail().opacity }}>
        <Text class="px-2 pb-1 text-muted-foreground" style={{ height: metrics().control, fontSize: metrics().label }}>{label("sidebar_locations")}</Text>
        <Each of={categories}>{category =>
          <LocationButton metrics={metrics()} selected={active().location().category === category()} label={label("filter_" + category())}
            icon={categoryIcons[category()]} testID={"category-" + category()} onPress={() => active().selectCategory(category())} />}</Each>
        <LocationButton metrics={metrics()} selected={inBin()} label={label("sidebar_recycle_bin")} icon={Recycle}
          testID="category-bin" onPress={() => active().selectCategory("bin")} />
      </View></View>
      <View class="flex-1 min-w-0 mb-1 bg-card" style={{ overflow: "hidden", borderRadius: shellLayout.panelRadius,
        marginRight: shellLayout.panelInset, borderTopLeftRadius: tabStrip.panelCorner() }}>
        <View focusable={false} class="flex-row items-center gap-1 pr-1 mx-1 mt-1 rounded border bg-card"
          style={{ height: metrics().row, borderColor: colors.input, paddingLeft: shellLayout.searchFieldPaddingLeft }}>
          <SourceScopeMenu open={sourceMenu()} onOpenChange={open => sourceMenu.set(open)} sources={sources()} selected={active().location().source} label={label} refresh={refreshSources}
            select={source => active().navigate({ source })} manage={origin => showDialog("folders", origin)} />
          <ToolbarInput ref={node => { searchInput = node; }} autoFocus testID="search-input"
            style={{ height: metrics().row - 2, fontSize: metrics().input }}
            onFocus={input.focus} onBlur={input.blur}
            onCompositionChange={({ composing }) => input.composition(composing)}
            onContextMenu={event => {
              const tab = active();
              void DesktopMenu.popup([
                { role: "undo", label: label("query_undo") }, { role: "redo", label: label("query_redo") }, { type: "separator" },
                { role: "cut", label: label("query_cut") }, { role: "copy", label: label("query_copy") },
                { role: "paste", label: label("query_paste") }, { role: "selectAll", label: label("edit_select_all") }, { type: "separator" },
                !inBin() && { label: label("toggle_exclude_hidden_label"), checked: preferences.search().excludeHidden, onSelect: () => preferences.toggle("excludeHidden") },
                !inBin() && { label: label("toggle_exclude_system_label"), checked: preferences.search().excludeSystem, onSelect: () => preferences.toggle("excludeSystem") },
                { label: label("query_clear"), onSelect: () => tab.navigate({ text: "", source: null }) },
              ], event.pagePosition);
            }}
            placeholder={label(inBin() ? "recycle_bin_filter_placeholder" : "search_placeholder")}
            accessibilityLabel={label(inBin() ? "recycle_bin_filter_label" : "search_box_label")} value={active().location().text}
            onChange={event => active().edit(event.value)} />
          <If when={!active().location().text && input.blurred() && !suspended()}>
            <View class="shrink-0 px-1"><ShortcutHint testID="search-shortcut" chord="Ctrl+F" visible ink={colors.foreground} /></View>
          </If>
          <If when={active().location().text}>
            <IconButton {...shellLayout.queryIconButton} icon={X} size="sm" accessibilityLabel={label("query_clear")} onPress={() => active().edit("")} />
          </If>
          <If when={!inBin()}><View class="bg-border" style={{ width: 1, height: 17.5 }} /></If>
          <Each of={inBin() ? [] : switches}>{item => {
            const name = () => label("toggle_" + item().key + "_label");
            const selected = () => active().flags()[item().flag];
            return <ToggleButton testID={"match-" + item().key} selected={selected()} accessibilityLabel={name()}
              tooltip={tooltipBubble(name(), { shortcut: item().shortcut })} onPress={() => toggleMatch(item().flag)}
              class="items-center justify-center rounded"
              focusVisibleStyle={selected() ? feedback.focusRing({ ink: colors.primaryForeground }) : feedback.hoverStyle()}
              style={{ width: metrics().row, height: metrics().control, borderWidth: 1, borderColor: "transparent" }} hoverStyle={selected() ? undefined : feedback.hoverStyle()}
              activeStyle={selected() ? undefined : feedback.press("ghost").activeStyle}
              selectedStyle={{ backgroundColor: colors.primary }}>
              <Text style={{ fontSize: metrics().label, color: selected() ? colors.primaryForeground : colors.mutedForeground }}>
                {item().text || label("toggle_pinyin_glyph")}</Text>
            </ToggleButton>;
          }}</Each>
        </View>
        <Each of={tables()} key={table => table.key}>{table =>
          <ResultsTable tab={table().tab} toasts={toasts} label={label} language={table().language} layout={table().layout}
            viewportWidth={panelWidth()} confirm={showDialog} blocked={searchBlocked()}
            modes={tableModes} metrics={metrics()} queryFocused={input.query()} blurQuery={() => searchInput?.blur()} />}</Each>
      </View>
    </View>
    <View testID="status-bar" class="flex-row items-center gap-1 px-2" style={{ height: metrics().row }}>
      <View focusable={false} class="shrink-0">
        <IconButton {...shellLayout.compactIconButton} testID="refresh-results" icon={RefreshCw} size="xs" accessibilityLabel={label("status_refresh")} tooltip={tooltipBubble(label("status_refresh"))} onPress={() => active().reload()} />
      </View>
      <Text class="flex-1 min-w-0 text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"], numberOfLines: 1, textOverflow: "ellipsis" }}>{preferences.error() || (livePaused() ? label("live_refresh_paused") : active().error()) || (count() != null ? Locale.resultCount(locale(), count()!, active().rows()?.totalSize) : "")}</Text>
      <If when={active().sort()[0].column === "ext"}>
        <Text testID="sort-ext" class="shrink-0 text-xs text-muted-foreground">{label("col_ext") + (active().sort()[0].descending ? " ↓" : " ↑")}</Text>
      </If>
      <If when={active().selectedCount() > 0}><Text class="shrink-0 px-2 text-xs text-muted-foreground" testID="selected-count"
        style={{ fontVariant: ["tabular-nums"] }}>{Locale.selectedCount(locale(), active().selectedCount())}</Text></If>
    </View>
    <If when={confirmation()}>{request => <ConfirmationPanel request={request()} cancel={label("delete_confirm_cancel")}
      close={closeDialog} />}</If>
    <If when={management()}>{which => <ManagementPanel which={which()} label={label} close={closeDialog}
      client={index} sources={sources()} updateSources={updateSources} language={locale()} />}</If>
    <If when={dialog() === "about"}><AboutPanel updates={updates} label={label} close={closeDialog} /></If>
    <Toaster queue={toasts} dismissLabel={label("toast_dismiss")} blocked={suspended()} />
  </View>;
}

mount(() => {
  const preferences = windowPreferences();
  const desktop = createDesktop(preferences);
  return <Window id="main" title="Cairn" defaultPosition="center" open={desktop.opening() !== null} closeOnPress={false}
    defaultSize={shellLayout.windowSize} minSize={shellLayout.windowSize}
    titleBar={{ style: "hidden", height: shellLayout.titleHeight, controlsOffset: { x: 0, y: 0 } }}>
    {() => <If when={preferences.ready()}>{() => SearchWindow(preferences, desktop)}</If>}
  </Window>;
});
