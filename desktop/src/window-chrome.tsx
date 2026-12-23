import { reduceMotion, signal, View, type ViewRef, type ViewStyle } from "nsh";
import { Icon } from "nsh-icon";
import { ArrowLeft, ArrowRight, ChevronDown, ChevronUp, PanelLeftClose } from "../lib/icons";
import { IconButton } from "../components/ui/button";
import { Menu, MenuContent, MenuCheckboxItem, MenuItem, MenuRadioItem, MenuSeparator, MenuSub, MenuSubContent, MenuSubTrigger, MenuTrigger } from "../components/ui/menu";
import { TitleBar } from "../components/title-bar";
import { DocumentTabs, type DocumentTab, type TabStrip } from "./document-tabs";
import { Brand, DesktopShell } from "cairn-native";
import { Wordmark } from "./wordmark";
import { IndexSettingsMenu, type IndexControls } from "./index-settings";
import type { Confirmation } from "../components/panel";
import { colors, feedback, motion } from "../lib/ui/theme";
import { shellLayout } from "../lib/shell-layout";
import { fadeTiming } from "../lib/shell-motion";
import { tooltipBubble } from "../components/ui/tooltip";
import { searchChoices, zoomChoices, type WindowPreferences } from "./preferences";

export type Management = "folders" | "journal";
export type SettingsPanel = Management | "about";
export type Label = (key: string) => string;

function BrandChevron(props: { open: boolean }) {
  const size = shellLayout.iconSize;
  const fade = (visible: boolean): ViewStyle => {
    const half = fadeTiming().duration / 2;
    return { opacity: visible ? 1 : 0, transitionProperty: "opacity", transitionDelay: visible ? half : 0,
      transitionDuration: half, transitionTimingFunction: "ease-out" };
  };
  return <View class="shrink-0 text-muted-foreground" style={{ width: size, height: size, pointerEvents: "none" }}>
    <Icon icon={ChevronDown} size={size} style={reduceMotion() ? fade(!props.open) : {
      ...motion.transition("transform", "fast"), transform: [{ rotate: props.open ? "-180deg" : "0deg" }],
    }} />
    <If when={reduceMotion()}><Icon icon={ChevronUp} size={size} class="absolute inset-0" style={fade(props.open)} /></If>
  </View>;
}

export function WindowChrome(props: {
  tabs: DocumentTab[]; active: DocumentTab; label: Label; strip: TabStrip; preferences: WindowPreferences;
  indexSettings: IndexControls; manage: (which: SettingsPanel | Confirmation, origin?: ViewRef) => void;
  menuOpen: boolean; setMenuOpen: (open: boolean) => void;
  toggleSidebar: () => void; activate: (id: string) => void; add: () => void; close: (id: string) => void;
}) {
  const settings = props.preferences;
  const brand = "data:image/svg+xml," + encodeURIComponent(Brand.mark());
  const autostart = signal<boolean | null>(null);
  function refreshAutostart() {
    try {
      autostart.set(DesktopShell.autostart());
    } catch (reason) {
      autostart.set(null);
      settings.error.set(String(reason));
    }
  }
  function toggleAutostart() {
    const enabled = !autostart();
    try {
      DesktopShell.setAutostart(enabled);
      autostart.set(enabled);
      settings.error.set("");
    } catch (reason) {
      settings.error.set(String(reason));
    }
  }
  let trigger: ViewRef | undefined;
  let selectedPanel: SettingsPanel | Confirmation | null = null;
  return <TitleBar contentClass="flex-row items-center" contentStyle={{ paddingHorizontal: 0, paddingLeft: 4, gap: 4 }} style={{ height: shellLayout.titleHeight, minHeight: shellLayout.titleHeight, borderBottomWidth: 0, backgroundColor: colors.background }}>
    <View class="flex-row items-center" style={{ width: shellLayout.sidebarWidth - 8 }}>
      <Menu open={props.menuOpen} onOpenChange={props.setMenuOpen} onOpen={refreshAutostart} onClose={() => {
        if (selectedPanel) props.manage(selectedPanel, trigger);
        selectedPanel = null;
      }}>
        <MenuTrigger>
          <View ref={node => { trigger = node; }} testID="brand-menu" focusVisibleStyle={feedback.focusRing()} accessibilityLabel={props.label("menu_settings")} role="button"
            accessibilityState={{ expanded: props.menuOpen }}
            hoverStyle={feedback.hoverStyle()} activeStyle={feedback.press("ghost").activeStyle}
            class="flex-row items-center gap-1 rounded px-2" style={{ height: shellLayout.titleButtonSize }}>
            <Icon icon={brand} size={20} class="text-foreground" />
            <Wordmark />
            <BrandChevron open={props.menuOpen} />
          </View>
        </MenuTrigger>
        <MenuContent minWidth={128} collisionPadding={8}>
          <MenuSub><MenuSubTrigger>{props.label("settings_theme_label")}</MenuSubTrigger>
            <MenuSubContent><Each of={["system", "light", "dark"] as const}>{item =>
              <MenuRadioItem value={item()} checked={settings.scheme() === item()} onSelect={() => settings.setScheme(item())}>
                {props.label("settings_theme_" + item())}
              </MenuRadioItem>}</Each></MenuSubContent>
          </MenuSub>
          <MenuSub><MenuSubTrigger testID="brand-zoom">{props.label("settings_zoom_label")}</MenuSubTrigger>
            <MenuSubContent><Each of={zoomChoices}>{item =>
              <MenuRadioItem testID={"brand-zoom-" + item()[0]} value={item()[0]} checked={settings.zoom() === item()[1]}
                onSelect={() => settings.setZoom(item()[1])}>
                {props.label("settings_zoom_" + item()[0])}
              </MenuRadioItem>}</Each></MenuSubContent>
          </MenuSub>
          <MenuSub><MenuSubTrigger testID="brand-language">{props.label("settings_language_label")}</MenuSubTrigger>
            <MenuSubContent><Each of={["system", "zh-CN", "en-US"]}>{item =>
              <MenuRadioItem testID={"brand-language-" + item()} value={item()} checked={settings.language() === item()} onSelect={() => settings.setLanguage(item())}>
                {props.label("settings_language_" + item().replace("-", "_").toLowerCase())}
              </MenuRadioItem>}</Each></MenuSubContent>
          </MenuSub>
          <MenuSub><MenuSubTrigger testID="brand-close">{props.label("settings_close_action")}</MenuSubTrigger>
            <MenuSubContent><Each of={["tray", "exit"] as const}>{item =>
              <MenuRadioItem testID={"brand-close-" + item()} value={item()} checked={settings.closeAction() === item()}
                onSelect={() => settings.setCloseAction(item())}>
                {props.label("settings_close_" + item())}
              </MenuRadioItem>}</Each></MenuSubContent>
          </MenuSub>
          <If when={autostart() != null}>
            <MenuCheckboxItem testID="brand-autostart" checked={autostart() === true}
              onSelect={toggleAutostart}>{props.label("settings_autostart")}</MenuCheckboxItem>
          </If>
          <MenuSeparator />
          <MenuSub>
            <MenuSubTrigger testID="brand-exclude-ignore">{props.label("settings_exclude_ignore")}</MenuSubTrigger>
            <MenuSubContent>
              <Each of={searchChoices.slice(0, 2)}>{choice =>
                <MenuCheckboxItem testID={"brand-" + choice()[0]} closeOnSelect={false} checked={settings.search()[choice()[0]]}
                  onSelect={() => settings.toggle(choice()[0])}>{props.label(choice()[1])}</MenuCheckboxItem>
              }</Each>
              <MenuSeparator />
              <Each of={searchChoices.slice(2)}>{choice =>
                <MenuCheckboxItem testID={"brand-" + choice()[0]} closeOnSelect={false} checked={settings.search()[choice()[0]]}
                  onSelect={() => settings.toggle(choice()[0])}>{props.label(choice()[1])}</MenuCheckboxItem>
              }</Each>
            </MenuSubContent>
          </MenuSub>
          <IndexSettingsMenu controls={props.indexSettings} label={props.label} confirm={request => { selectedPanel = request; }} />
          <MenuItem testID="open-folders" onSelect={() => { selectedPanel = "folders"; }}>{props.label("settings_source_kind_folder")}</MenuItem>
          <MenuItem testID="open-journal" onSelect={() => { selectedPanel = "journal"; }}>{props.label("menu_index_journal_open")}</MenuItem>
          <MenuSeparator />
          <MenuItem testID="open-about" onSelect={() => { selectedPanel = "about"; }}>{props.label("settings_section_about")}</MenuItem>
        </MenuContent>
      </Menu>
      <View class="flex-1" />
      <View focusable={false} class="flex-row items-center gap-1">
        <IconButton icon={ArrowLeft} size="sm" {...shellLayout.compactIconButton} accessibilityLabel={props.label("nav_back")}
          accessibilityHint={props.active.canBack() ? undefined : props.label("nav_back_unavailable")}
          tooltip={tooltipBubble(props.active.canBack() ? props.label("nav_back") : props.label("nav_back_unavailable"), { shortcut: "Alt+←", placement: "bottom" })}
          disabled={!props.active.canBack()} onPress={() => props.active.back()} />
        <IconButton icon={ArrowRight} size="sm" {...shellLayout.compactIconButton} accessibilityLabel={props.label("nav_forward")}
          accessibilityHint={props.active.canForward() ? undefined : props.label("nav_forward_unavailable")}
          tooltip={tooltipBubble(props.active.canForward() ? props.label("nav_forward") : props.label("nav_forward_unavailable"), { shortcut: "Alt+→", placement: "bottom" })}
          disabled={!props.active.canForward()} onPress={() => props.active.forward()} />
        <IconButton icon={PanelLeftClose} size="sm" {...shellLayout.compactIconButton} testID="sidebar-toggle" accessibilityLabel={props.label("sidebar_toggle")}
          tooltip={tooltipBubble(props.label("sidebar_toggle"), { shortcut: "Ctrl+\\", placement: "bottom" })} onPress={props.toggleSidebar} />
      </View>
    </View>
    <DocumentTabs tabs={props.tabs} active={props.active} strip={props.strip} label={props.label}
      activate={props.activate} close={props.close} add={props.add} />
  </TitleBar>;
}
