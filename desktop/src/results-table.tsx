import { AnimatedValue, cleanup, computed, effect, keymap, linkedSignal, PanResponder, pixelRatio, reduceMotion, signal, Text, untracked, View, windowSize, type ViewRef } from "nsh";
import { ContextMenu } from "nsh/base";
import type { MenuItem } from "nsh/desktop";
import { Locale, Shell, type SearchRow } from "cairn-native";
import { Icon } from "nsh-icon";
import { ChevronDown, ChevronUp } from "../lib/icons";
import { DataTable, type DataTableColumn, type DataTableRef } from "../components/ui/data-table";
import { MenuCheckboxItem, MenuItem as MenuRow, menuPopup, MenuSeparator } from "../components/ui/menu";
import { ToolbarInput } from "../components/toolbar-input";
import type { SearchTab } from "./search-tab";
import { baseColumns, propertyColumns, type Column } from "./preferences";
import { feedback, shape } from "../lib/ui/theme";
import { ResultStatus } from "./result-status";
import { shellLayout, searchMetrics, type SearchMetrics } from "../lib/shell-layout";
import { fadeTiming } from "../lib/shell-motion";
import type { Confirmation } from "../components/panel";
import type { ToastSink } from "../components/ui/toast";
import { fileActionFailed, openResult, resultCommandBindings, resultCommands, resultMenu, resultPath, type ResultActions, type ResultCommand } from "./result-menu";
import { ContentPreview, createPreview } from "./content-preview";
import { resultIcons } from "./result-icon";
import { highlightSegments } from "./highlights";
import { createScrollHints } from "../components/ui/tooltip";
import { createRejectShake } from "../lib/ui/motion";

import { minimumWidths, type ResultColumns } from "./result-columns";

type Labels = (key: string) => string;
const menuClientInset = 8;
const standardMetrics = searchMetrics(1);
const tabularColumns = new Set<string>(["size", "modified", "created", "length", "dimensions", "framerate"]);

function ColumnDivider(props: { column: Column; width: number; resize: (width: number) => void; commit: () => void; fit: () => void }) {
  let start = 0;
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderTerminationRequest: () => false,
    onPanResponderGrant: () => { start = props.width; },
    onPanResponderRelease: () => props.commit(),
    onPanResponderMove: (_, gesture) => props.resize(start + gesture.dx),
  });
  return <View {...pan.panHandlers} testID={"resize:" + props.column} class="absolute right-0 inset-y-0 w-2 items-center group"
    style={{ cursor: "col-resize" }} onPress={event => { if (event.clickCount === 2) props.fit(); }}>
    <View class="h-full w-px bg-transparent group-hover:bg-border group-active:bg-border" style={{ pointerEvents: "none" }} />
  </View>;
}

function ResultsReveal(props: { tab: SearchTab; top: number }) {
  const tab = props.tab;
  const revision = untracked(tab.reveal);
  const opacity = new AnimatedValue(reduceMotion() ? 0.18 : 0.65);
  const finish = () => {
    if (untracked(tab.reveal) === revision) tab.reveal.set(null);
  };
  let started = false;
  cleanup(() => { void opacity.stop(); finish(); });
  return <View testID="results-reveal" accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
    class="absolute left-0 right-0 bottom-0 bg-card" style={{ top: props.top, pointerEvents: "none", opacity }}
    onLayout={() => {
      if (started) return;
      started = true;
      void opacity.timing(0, fadeTiming()).then(({ finished }) => { if (finished) finish(); });
    }} />;
}

export type TableEdit = { row: SearchRow; stage: "editing" | "saving" };
export type TableMenu = {
  items: MenuItem[]; point: { x: number; y: number }; origin: { x: number; y: number };
  outer: { width: number; height: number } | null;
};

export function createTableModes(reset: () => unknown) {
  const editing = linkedSignal<TableEdit | null>(() => { reset(); return null; });
  const contextMenu = linkedSignal<TableMenu | null>(() => { reset(); return null; });
  const busy = computed(() => editing() !== null || contextMenu() !== null);
  return { editing, contextMenu, busy };
}
export type TableModes = ReturnType<typeof createTableModes>;

export function ResultsTable(props: { tab: SearchTab; label: Labels; language: string; layout: ResultColumns; viewportWidth: number;
  toasts: ToastSink; confirm: (request: Confirmation) => void; blocked: boolean; metrics?: SearchMetrics; modes: TableModes; queryFocused?: boolean; blurQuery?: () => void;
}) {
  const tab = untracked(() => props.tab);
  const metrics = () => props.metrics ?? standardMetrics;
  const awaiting = computed(() => props.tab.awaitingViewport());
  const { Hint, onScroll, onMouseMove } = createScrollHints(() => awaiting());
  const toasts = props.toasts;
  let degradedShown = false;
  const syncDegraded = (rows: ReturnType<SearchTab["rows"]>) => {
    const degraded = rows?.propertyIndexDisabled === true;
    if (degraded === degradedShown) return;
    degradedShown = degraded;
    if (degraded) toasts.show({ id: "property-index", kind: "warning", title: props.label("query_degraded_property_index") });
    else toasts.dismiss("property-index");
  };
  cleanup(tab.onResult(result => {
    syncDegraded(typeof result === "object" && "current" in result ? result : undefined);
  }));
  cleanup(() => {
    if (degradedShown) {
      degradedShown = false;
      toasts.dismiss("property-index");
    }
    toasts.dismiss("rename-" + tab.id);
  });
  const range = signal({ start: tab.firstVisibleRow, end: tab.firstVisibleRow + 40 });
  const { editing, contextMenu } = props.modes;
  const menuItems = computed(() => contextMenu()?.items);
  const menuAnchor = computed(() => {
    const menu = contextMenu();
    if (!menu) return { x: 0, y: 0 };
    if (!menu.outer) return { x: menu.point.x - menu.origin.x, y: menu.point.y - menu.origin.y };
    const size = windowSize();
    const scale = pixelRatio();
    const pixels = (value: number) => Math.round(value * scale);
    const inset = Math.ceil(menuClientInset * scale);
    const fit = (start: number, end: number) => Math.max(inset, Math.min(start, end)) / scale;
    const lastX = pixels(size.width) - inset - pixels(menu.outer.width);
    const lastY = pixels(size.height) - inset - pixels(menu.outer.height);
    const clickY = pixels(menu.point.y);
    const rootX = fit(pixels(menu.point.x), lastX);
    const rootY = fit(clickY <= lastY ? clickY : clickY - pixels(menu.outer.height), lastY);
    return { x: rootX - menu.origin.x, y: rootY - menu.origin.y };
  });
  const isBin = () => props.tab.location().category === "bin";
  const title = (key: Column) => props.label("col_" + (isBin() && key === "path" ? "original_location" :
    isBin() && key === "modified" ? "deleted" : key));
  let table: DataTableRef | undefined;
  let surface: ViewRef | undefined;
  effect(() => {
    const rows = tab.rows();
    if (!table || !rows || untracked(range).start === tab.firstVisibleRow) return;
    if (untracked(() => rows.current().length)) table.scrollToRow(tab.firstVisibleRow);
  });
  const closeContextMenu = () => { contextMenu.set(null); table?.clearMenuTarget(); };
  keymap.bind("ctrl+a", () => {
    if (props.blocked || contextMenu() || editing()) return;
    const selection = props.tab.selectAllLoaded();
    if (selection.truncated) toasts.show({ id: "selection-limit", kind: "warning",
      title: props.label("selection_limit_title"), description: Locale.selectionLimit(props.language, selection.count) });
    else toasts.dismiss("selection-limit");
  });
  const source = () => props.tab.rows()?.current();
  effect(() => {
    if (!props.queryFocused || props.blocked || contextMenu()) return;
    table?.blur();
    const enterTable = () => {
      if (!source()?.length) return;
      const row = Math.max(0, props.tab.selected());
      props.blurQuery?.();
      props.tab.plainSelect(row);
      table?.select({ row });
      table?.focus();
    };
    cleanup(keymap.bind({ up: enterTable, down: enterTable, enter: () => open(0) }, { when: "always" }));
  });
  const definitions = untracked(() => props.layout.order());
  const fitted = computed(() => props.layout.fit(props.viewportWidth).widths);
  const columns = computed(() => {
    const widths = fitted();
    return definitions.map((key): DataTableColumn => {
      const next = props.layout.neighbor(key);
      return {
        key, title: title(key), hidden: props.layout.hidden().includes(key),
        width: widths[key], minWidth: minimumWidths[key],
        maxWidth: next && widths[key] + widths[next] - minimumWidths[next],
        cellClass: key === "name" ? "ps-3" : undefined,
      };
    });
  });
  const visible = computed(() => {
    const data = source();
    if (!data) return [];
    const end = Math.min(range().end, data.length);
    const page: Partial<SearchRow>[] = [];
    for (let index = range().start; index < end; index++) {
      const row = data.at(index).result;
      page.push(row ? { ...row, ...row.details } : {});
    }
    return page;
  });
  const preview = createPreview(() => props.tab, range, () => props.blocked || !!contextMenu() || !!editing());
  const open = (index: number) => {
    if (props.blocked) return;
    const row = source()?.at(index).result;
    if (!row) return;
    void openResult(row, props.language)?.catch(error => fileActionFailed(toasts, props.label, error));
  };
  const renameInvalid = signal(false);
  const renameReject = signal(0);
  const renameShake = createRejectShake(() => renameReject() || undefined);
  const clearRenameError = () => {
    renameInvalid.set(false);
    toasts.dismiss("rename-" + tab.id);
  };
  const beginName = (row: SearchRow) => {
    clearRenameError();
    editing.set({ row, stage: "editing" });
  };
  const cancelName = () => {
    if (editing()?.stage !== "editing") return;
    editing.set(null);
    clearRenameError();
    table?.focus();
  };
  const commitName = async (value: string) => {
    const draft = editing();
    if (draft?.stage !== "editing") return;
    if (value === draft.row.name) { cancelName(); return; }
    const tab = props.tab;
    editing.set({ row: draft.row, stage: "saving" });
    try {
      const renamed = await Shell.rename(resultPath(draft.row), value, props.language);
      clearRenameError();
      editing.set(null);
      if (renamed) tab.reload();
      table?.focus();
    } catch (error) {
      editing.set(draft);
      renameInvalid.set(true);
      renameReject.update(count => count + 1);
      toasts.show({ id: "rename-" + tab.id, kind: "error", escape: "passThrough", title: props.label("rename_failed_title"),
        description: error instanceof Error ? error.message : String(error) });
    }
  };
  const actions: ResultActions = {
    rename: beginName, confirm: props.confirm, language: props.language, toasts, blocked: () => props.blocked,
    revealLimit: (count, limit) => Locale.revealLimit(props.language, count, limit),
  };
  for (const [command, binding] of Object.entries(resultCommandBindings) as [ResultCommand, (typeof resultCommandBindings)[ResultCommand]][]) {
    for (const key of binding.keys) {
      keymap.bind(key, () => {
        if (props.blocked || contextMenu() || editing()) return;
        const targets = props.tab.selectionTargets();
        if (targets) resultCommands(targets, props.tab, props.label, actions)[command]?.();
      }, { when: "notEditing", overFocused: true });
    }
  }
  return <View ref={node => { surface = node; }} class="flex-1" style={{ minHeight: 0 }}
    onLayout={() => syncDegraded(tab.rows())}
    onWheel={onScroll} onMouseMove={onMouseMove}
    onTouchStart={event => event.stopPropagation()}
    onMouseUp={event => {
      if (event.button !== "left" || contextMenu()) return;
      const y = event.position.y;
      if (y < metrics().header || y >= metrics().header + (source()?.length ?? 0) * metrics().row) props.tab.clearSelection();
    }}>
    <DataTable ref={node => {
      table = node;
      if (tab.firstVisibleRow) node.scrollToRow(tab.firstVisibleRow);
    }} class="flex-1" testID="results-table" accessibilityLabel={props.label("result_list_label")}
    columns={columns()} classes={{ root: "bg-card border-0 rounded-none", row: "border-t-0 border-transparent",
      header: "bg-card border-b border-line", headerContent: "",
      headerCell: "ps-0 pe-0",
      rowSelected: "bg-accent", cell: "px-2" }}
    styles={{ row: { clipPath: `inset(0 ${shellLayout.panelInset}px round ${shape.control}px)` } }}
    style={{ borderWidth: 0 }} fontSize={metrics().label} rowCount={tab.tableRowCount()} dataStart={range().start}
    data={visible()} rowClasses={visible().map((_, offset) => props.tab.hasSelected(range().start + offset) ? "bg-accent" : "")}
    rowHeight={metrics().row} headerHeight={metrics().header} rowSelectable columnSelectable={false}
    cellSelectable={false} selectOnModifierPress={false} stripe={false} resizableColumns={false} scrollbar
    movableColumns sort={{ key: props.tab.sort()[0].column, direction: props.tab.sort()[0].descending ? "descending" : "ascending" }}
    onColumnPress={({ column, shift }) => props.tab.order(definitions[column], shift)}
    onColumnResize={({ key, width }) => {
      props.layout.resize(key as Column, width, props.viewportWidth);
      props.layout.commitWidths();
    }}
    onColumnMove={({ order }) => {
      const hidden = props.layout.hidden();
      let shown = 0;
      props.layout.order.set(props.layout.order().map(key => hidden.includes(key) ? key : order[shown++] as Column));
    }}
    onContextMenu={async event => {
      if (props.blocked || tab.awaitingViewport()) return;
      let items: MenuItem[] | undefined;
      if (event.row != null) {
        const row = source()?.at(event.row).result;
        if (!row) return;
        props.tab.focusRowForContext(event.row);
        const targets = props.tab.selectionTargets();
        if (!targets) return;
        items = resultMenu(targets, props.tab, props.label, actions);
      } else if (event.column != null) {
        const visibility = props.layout.hidden;
        const choices = isBin() ? [] : [...baseColumns, ...propertyColumns].map(key => ({
          label: title(key), checked: !visibility().includes(key), disabled: key === "name",
          onSelect: () => props.layout.toggle(key),
        }));
        const separator: MenuItem = { type: "separator" };
        items = [...choices.slice(0, baseColumns.length),
          ...(choices.length ? [separator] : []), ...choices.slice(baseColumns.length),
          ...(choices.length ? [separator] : []),
          { label: props.label("sort_reverse"), onSelect: () => props.tab.order(props.tab.sort()[0].column, true) }];
      }
      if (!items) return;
      // The event point is in root coordinates; the anchor is absolute within this surface.
      const origin = (await surface?.measure())?.pagePosition;
      if (!origin || tab.awaitingViewport()) return;
      contextMenu.set({ items, point: { x: event.x, y: event.y }, origin, outer: null });
    }}
    renderHeaderCell={cell => {
      const rank = () => props.tab.sort().findIndex(item => item.column === cell.key);
      const key = cell.key as Column;
      return <View class="flex-1 min-w-0" style={{ height: metrics().header }}>
        <View class="group flex-1 flex-row items-center min-w-0">
          <View testID={"header-fill-" + key} class={`absolute inset-0 rounded group-${feedback.hoverClass} group-${feedback.pressClass}`}
            style={{ margin: shellLayout.panelInset, pointerEvents: "none" }} />
          <View testID={"column-" + key} class="flex-1 flex-row items-center min-w-0 mr-1" style={{ marginLeft: key === "name" ? shellLayout.contentInset : shellLayout.itemGap }}>
            <Text class="flex-1 min-w-0 text-muted-foreground" style={{ fontSize: metrics().label, numberOfLines: 1 }}>{cell.title}</Text>
            <If when={rank() >= 0}><View class="flex-row items-center shrink-0 mr-1" testID={"sort-" + cell.key + (props.tab.sort()[rank()]?.descending ? "-desc" : "-asc")}>
              <If when={props.tab.sort().length > 1}><Text class="text-xs text-muted-foreground">{rank() + 1}</Text></If>
              <Icon icon={props.tab.sort()[rank()]?.descending ? ChevronDown : ChevronUp} size={12} class="text-muted-foreground" />
            </View></If>
          </View>
        </View>
        <If when={props.layout.neighbor(key)}><ColumnDivider column={key} width={fitted()[key]}
          resize={width => props.layout.resize(key, width, props.viewportWidth)} commit={() => props.layout.commitWidths()}
          fit={() => { void table?.fitColumn(key); }} /></If>
      </View>;
    }}
    selection={props.tab.hasSelected(props.tab.selected()) ? { row: props.tab.selected() } : {}}
    onSelectionChange={selection => {
      if (!selection) props.tab.clearSelection();
      else if (selection.range) props.tab.selectRangeRows(selection.range.start.row, selection.range.end.row, selection.row ?? selection.range.end.row);
      else if (selection.row != null) props.tab.plainSelect(selection.row);
    }}
    onRowPress={({ row, control, shift }) => props.tab.pressRow(row, control, shift)}
    onRowActivate={({ row }) => open(row)}
    renderCell={cell => {
      const result = () => visible()[cell.row - range().start];
      const cellText = () => {
        const ranges = cell.key === "name" ? result()?.nameHighlights : cell.key === "path" ? result()?.pathHighlights : undefined;
        if (!ranges?.length) return cell.text;
        return highlightSegments(cell.text, ranges).map(segment => segment.match
          ? <Text class="text-foreground" style={{ fontWeight: "600" }}>{segment.text}</Text> : segment.text);
      };
      const isEditingName = () => {
        const draft = editing()?.row;
        return cell.key === "name" && draft != null && draft.name === cell.text && draft.path === result()?.path;
      };
      return <View class="flex-1 min-w-0 flex-row items-center gap-2" style={{ height: metrics().row, gap: metrics().gap }}
        testID={cell.key === "name" && cell.text && !isEditingName() ? "result-row-" + cell.row : undefined}>
        <If when={cell.key === "name" ? result()?.icon : undefined}>{icon =>
          <Icon icon={resultIcons[icon()]} size={metrics().icon} class="shrink-0 text-muted-foreground" />}
        </If>
        <If when={isEditingName()}
          else={<Text testID={cell.key === "name" && cell.text ? "result-name-" + cell.row : undefined}
            tooltip={cell.text && (cell.key === "name" || cell.key === "path") && !preview.active() ? <Hint>{cell.text}</Hint> : undefined}
            class={cell.selected ? "flex-1 min-w-0 text-foreground" : "flex-1 min-w-0 text-muted-foreground"}
            style={{ fontSize: metrics().label, numberOfLines: 1, textOverflow: "ellipsis", ...(tabularColumns.has(cell.key) ? { fontVariant: ["tabular-nums"] } : {}) }}>{cellText()}</Text>}>
          <View class="flex-1 min-w-0" style={renameShake.style()}>
          <ToolbarInput testID="rename-result" focusStyle={feedback.focusRing()} autoFocus defaultValue={cell.text} submitBehavior="submit"
            readonly={editing()?.stage === "saving"} style={{ fontFamily: "system-ui", fontSize: metrics().label, height: metrics().row - 2 }}
            accessibilityLabel={props.label("ctx_rename")} accessibilityState={{ invalid: renameInvalid() }}
            ref={node => {
              const dot = cell.text.lastIndexOf(".");
              node.setSelection(0, dot > 0 && dot + 1 < cell.text.length ? dot : cell.text.length);
            }}
            onKeyPress={({ key }) => { if (key === "Escape") cancelName(); }}
            onChange={clearRenameError}
            onBlur={() => { if (editing()?.stage === "editing") { editing.set(null); clearRenameError(); } }}
            onSubmit={({ text }) => void commitName(text)} />
          </View>
        </If>
        <If when={cell.key === "name" && !isEditingName() && (result()?.snippetCount ?? 0) > 0}>
          <ContentPreview preview={preview} row={cell.row} count={result()!.snippetCount!} label={props.label("result_content_match")} />
        </If>
      </View>;
    }}
    onDoublePress={({ target }) => { if (target.row != null) open(target.row); }}
    onVisibleRowsChange={({ range: next }) => {
      if (range().start !== next.start) onScroll();
      if (next.end > next.start) {
        tab.firstVisibleRow = next.start;
        tab.visibleRowCount = next.end - next.start;
      }
      if (range().start !== next.start || range().end !== next.end) range.set(next);
    }}
    />
    <If when={props.tab.notice() || source()?.length === 0}>
      <ResultStatus tab={props.tab} label={props.label} language={props.language} top={metrics().header} />
    </If>
    <If when={props.tab.reveal() != null}><ResultsReveal tab={props.tab} top={metrics().header} /></If>
    <ContextMenu open={contextMenu() != null} presentation="popover" offset={0} margin={menuClientInset}
      popupStyle={menuPopup().popupStyle} popupStartingStyle={menuPopup().popupStartingStyle}
      backdropStyle={menuPopup().backdropStyle}
      onOpenChange={event => { if (!event.open) closeContextMenu(); }}
      onClose={() => table?.clearMenuTarget()}
      onPosition={event => {
        const menu = contextMenu();
        if (!menu) return;
        const { width, height } = event.bounds.size;
        if (menu.outer?.width === width && menu.outer?.height === height) return;
        contextMenu.set({ ...menu, outer: { width, height } });
      }}
      trigger={<View style={{ position: "absolute", left: menuAnchor().x, top: menuAnchor().y, width: 0, height: 0 }} />}>
      {menuItems()?.map((item, index) => "type" in item ? <MenuSeparator /> :
        item.checked != null ? <MenuCheckboxItem testID={"context-menu-item-" + index} accessibilityLabel={item.label} checked={item.checked} disabled={item.disabled} shortcut={item.shortcut}
          onSelect={() => item.onSelect?.()}>{item.label}</MenuCheckboxItem> :
        <MenuRow testID={"context-menu-item-" + index} accessibilityLabel={item.label} disabled={item.disabled} destructive={item.destructive} shortcut={item.shortcut} onSelect={() => item.onSelect?.()}>{item.label}</MenuRow>)}
    </ContextMenu>
  </View>;
}
