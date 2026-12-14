import { computed, signal, Text, View } from "nsh";
import { Locale, type ResultArtwork } from "cairn-native";
import { Icon } from "nsh-icon";
import { Play, RefreshCw, RotateCw } from "nsh-icon-lucide";
import { IconButton } from "../components/ui/button";
import { tooltipBubble } from "../components/ui/tooltip";
import { feedback } from "../lib/ui/theme";
import { ResultIllustration } from "./result-illustration";
import { shellLayout } from "../lib/shell-layout";
import { refreshFailureLabels, type ResultNotice, type SearchTab } from "./search-tab";

type Presentation = { art: ResultArtwork; message: string; action?: "service_start_button" | "service_retry_button" | "index_status_retry" | "status_refresh" };

const notices: Record<ResultNotice, Presentation> = {
  binUnavailable: { art: "terminal", message: "recycle_bin_unavailable_title", action: "index_status_retry" },
  serviceMissing: { art: "terminal", message: "service_not_installed_title" },
  serviceStopped: { art: "terminal", message: "service_not_running_title", action: "service_start_button" },
  unreachable: { art: "terminal", message: refreshFailureLabels.unreachable, action: "service_retry_button" },
  timeout: { art: "terminal", message: refreshFailureLabels.timeout, action: "index_status_retry" },
  incompatible: { art: "terminal", message: "service_incompatible_title" },
  unauthorized: { art: "terminal", message: "service_unauthorized_title" },
  searchFailed: { art: "terminal", message: refreshFailureLabels.searchFailed, action: "index_status_retry" },
  contentFailed: { art: "terminal", message: "empty_content_error_title", action: "status_refresh" },
  contentUnreadable: { art: "feeder", message: "empty_content_unreadable_title", action: "status_refresh" },
  contentBuilding: { art: "feeder", message: "empty_content_backfilling_title", action: "status_refresh" },
  contentDisabled: { art: "feeder", message: "empty_content_disabled_title" },
  tooManyTerms: { art: "feeder", message: "query_too_complex_title" },
  contentEmpty: { art: "catalog", message: "empty_content_scope_line" },
};

function presentation(tab: SearchTab): Presentation {
  const notice = tab.notice();
  if (notice) return notices[notice];
  const { category, text, source } = tab.location();
  if (category === "bin") {
    return { art: "catalog", message: text.trim() ? "recycle_bin_no_matches_title" : "recycle_bin_empty_title" };
  }
  const emptyIndex = category === "all" && source == null && !text.trim();
  return { art: "catalog", message: emptyIndex ? "empty_index_empty_title" : "empty_no_matches" };
}

const introduced = new WeakSet<SearchTab>();

export function ResultStatus(props: { tab: SearchTab; label: (key: string) => string; language: string; top: number }) {
  const status = computed(() => presentation(props.tab));
  const introduce = status().art === "catalog" && !props.tab.location().text.trim() && !introduced.has(props.tab);
  if (introduce) introduced.add(props.tab);
  const hovered = signal<ResultNotice | undefined>(undefined);
  const message = () => props.tab.notice() === "tooManyTerms" ? Locale.queryLimit(props.language) : props.label(status().message);
  return <View testID="empty-results" class="absolute left-0 right-0 bottom-0 items-center justify-center gap-3 px-3"
    style={{ top: props.top, pointerEvents: "box-none" }}>
    <ResultIllustration art={status().art} introduce={introduce} engaged={props.tab.canRetry() && hovered() === props.tab.notice()} />
    <View class="flex-row items-center justify-center gap-0.5 min-w-0" style={{ maxWidth: "100%" }}>
      <Text testID="empty-message" class="text-sm text-foreground min-w-0" accessibilityLiveRegion="polite"
        style={{ textAlign: "center", maxWidth: 460, flexShrink: 1 }}>{message()}</Text>
      <If when={status().action}>{action =>
        <IconButton testID="result-retry" size="sm" {...shellLayout.compactIconButton} disabled={!props.tab.canRetry()}
          accessibilityLabel={props.label(action())} tooltip={tooltipBubble(props.label(action()))}
          focusVisibleStyle={feedback.hoverStyle()} onMouseEnter={() => hovered.set(props.tab.notice())} onMouseLeave={() => hovered.set(undefined)}
          onPress={() => {
            if (!props.tab.canRetry()) return;
            hovered.set(undefined);
            if (action() === "service_start_button") void props.tab.startService();
            else props.tab.reload();
          }}>
          <Icon icon={action() === "service_start_button" ? Play : action() === "status_refresh" ? RefreshCw : RotateCw} size={shellLayout.iconSize} class="text-muted-foreground" />
        </IconButton>}
      </If>
    </View>
  </View>;
}
