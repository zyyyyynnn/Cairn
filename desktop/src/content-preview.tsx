import { keymap, linkedSignal, Text, View } from "nsh";
import type { ContentSnippet } from "cairn-native";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "../components/ui/hover-card";
import { feedback } from "../lib/ui/theme";
import { highlightSegments } from "./highlights";
import type { ResultRows } from "./search-rows";
import type { SearchTab } from "./search-tab";
import { shellLayout } from "../lib/shell-layout";

interface Preview {
  rows: ResultRows;
  row: number;
  mode: "hover" | "pinned";
  snippets: ContentSnippet[];
}

export function createPreview(tab: () => SearchTab, range: () => { start: number; end: number }, blocked: () => boolean) {
  let requested: Preview | null = null;
  const setActive = (next: Preview | null) => { requested = next; active.set(next); };
  const active = linkedSignal<Preview | null>(() => {
    const request = requested;
    if (!request) return null;
    if (blocked() || tab().rows() !== request.rows || request.row < range().start || request.row >= range().end ||
      (request.mode === "pinned" && tab().selected() !== request.row)) {
      // Clear the stored request so returning to a valid range does not resurrect a dismissed preview.
      requested = null;
      return null;
    }
    return request;
  });
  const show = (row: number, mode: Preview["mode"]) => {
    const rows = tab().rows();
    if (blocked() || !rows?.preview) return;
    const snippets = rows.preview(row);
    if (snippets.length) setActive({ rows, row, mode, snippets });
  };
  const toggle = (row: number) => {
    const current = active();
    if (current?.row === row && current.mode === "pinned") setActive(null);
    else show(row, "pinned");
  };
  keymap.bind("alt+space", () => {
    const row = tab().selected();
    if (row >= 0 && tab().rows()?.peek(row)?.snippetCount) toggle(row);
  }, { when: "notEditing", overFocused: true });
  return {
    active,
    pin(row: number) {
      tab().plainSelect(row);
      toggle(row);
    },
    change(row: number, open: boolean, reason: string) {
      const current = active();
      if (open) {
        if (current?.mode !== "pinned") show(row, "hover");
      } else if (current?.row === row && (current.mode !== "pinned" || (reason !== "hover" && reason !== "focus"))) {
        setActive(null);
      }
    },
  };
}

export function ContentPreview(props: { preview: ReturnType<typeof createPreview>; row: number; count: number; label: string }) {
  const current = () => {
    const active = props.preview.active();
    return active?.row === props.row ? active : null;
  };
  const label = () => props.count > 1 ? props.label + " (" + props.count + ")" : props.label;
  return <HoverCard open={!!current()} openDelay={180} closeDelay={current()?.mode === "pinned" ? Infinity : 120}
    onOpenChange={(open, details) => props.preview.change(props.row, open, details.reason)}>
    <HoverCardTrigger>
      <View role="button" testID={"content-match-" + props.row} accessibilityLabel={label()}
        class={"shrink-0 rounded-sm px-1.5 py-0.5 focus-visible:bg-accent " + feedback.hoverClass + " " + feedback.pressClass}
        classList={{ "bg-accent": !!current() }} onPress={() => props.preview.pin(props.row)}>
        <Text class={current() ? "text-foreground" : "text-muted-foreground"} style={{ fontSize: shellLayout.labelSize }}>{label()}</Text>
      </View>
    </HoverCardTrigger>
    <HoverCardContent testID="content-preview" compact width={360} align="end" sideOffset={4} collisionPadding={8}
      class="bg-popover rounded-lg" style={{ gap: 8 }}>
      {current()?.snippets.map((snippet, index) =>
        <View class={index === 0 ? "" : "border-t border-line pt-2"}>
          <Text class="text-muted-foreground" style={{ fontSize: shellLayout.labelSize, lineHeight: 19, numberOfLines: 4, textOverflow: "ellipsis" }}>
            {highlightSegments(snippet.text, snippet.highlights).map(segment => segment.match
              ? <Text class="text-foreground" style={{ fontWeight: "600" }}>{segment.text}</Text> : segment.text)}
          </Text>
        </View>)}
    </HoverCardContent>
  </HoverCard>;
}
