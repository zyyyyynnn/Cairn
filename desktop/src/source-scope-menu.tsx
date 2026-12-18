import { Text, type ViewRef } from "nsh";
import { ListFilter } from "../lib/icons";
import { IconButton } from "../components/ui/button";
import { Menu, MenuContent, MenuItem, MenuRadioItem, MenuSeparator, MenuTrigger, menuItemLabel } from "../components/ui/menu";
import { tooltipBubble } from "../components/ui/tooltip";
import { shellLayout } from "../lib/shell-layout";

export function SourceScopeMenu(props: {
  sources: readonly { id: number; root: string }[];
  selected: number | null;
  label: (key: string) => string;
  refresh: () => void;
  select: (source: number | null) => void;
  manage: (origin?: ViewRef) => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  let trigger: ViewRef | undefined;
  let manageOnClose = false;
  function setOpen(value: boolean) {
    if (value && !props.open) props.refresh();
    props.onOpenChange(value);
  }
  return <Menu open={props.open} onOpenChange={setOpen} onClose={() => {
    if (manageOnClose) props.manage(trigger);
    manageOnClose = false;
  }}>
    <MenuTrigger>
      <IconButton ref={node => { trigger = node; }} {...shellLayout.queryIconButton} testID="scope-select" icon={ListFilter} size="xs"
        accessibilityLabel={props.label("scope_select")} tooltip={tooltipBubble(props.label("scope_select"))}
        onContextMenu={() => setOpen(true)} />
    </MenuTrigger>
    <MenuContent minWidth={shellLayout.scopeMenu.minWidth} popupStyle={{ maxWidth: shellLayout.scopeMenu.maxWidth }} collisionPadding={8}>
      <MenuRadioItem value="all" checked={props.selected == null} onSelect={() => props.select(null)}>{props.label("scope_all")}</MenuRadioItem>
      <Each of={props.sources} key={item => item.id}>{item =>
        <MenuRadioItem value={String(item().id)} accessibilityLabel={item().root} checked={props.selected === item().id} onSelect={() => props.select(item().id)}>
          <Text tooltip={tooltipBubble(item().root)} style={{ ...menuItemLabel(), minWidth: 0, flexShrink: 1, textOverflow: "ellipsis-middle" }}>{item().root}</Text>
        </MenuRadioItem>
      }</Each>
      <MenuSeparator />
      <MenuItem testID="scope-manage" onSelect={() => { manageOnClose = true; }}>{props.label("scope_manage")}</MenuItem>
    </MenuContent>
  </Menu>;
}
