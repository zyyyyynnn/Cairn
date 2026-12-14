import { batch, computed, effect, setColorScheme, signal, Storage } from "nsh";
import { Locale } from "cairn-native";

export const baseColumns = ["name", "path", "size", "modified"] as const;
export const propertyColumns = ["created", "length", "author", "tags", "dimensions", "framerate"] as const;
export type BaseColumn = typeof baseColumns[number];
export type Column = BaseColumn | typeof propertyColumns[number];
export type SortKey = { column: Column | "ext"; descending: boolean };
export const defaultWeights: Record<BaseColumn, number> = { name: 310, path: 360, size: 110, modified: 160 };
export const defaultSort: SortKey[] = [{ column: "name", descending: false }];
export const defaultSearch = {
  excludeHidden: false, excludeSystem: false, ignorePunctuation: false,
  ignoreWhitespace: false, ignoreDiacritics: false,
};
export type SearchPreferences = typeof defaultSearch;
type Scheme = "system" | "light" | "dark";

export const zoomChoices = [["compact", 0.9], ["standard", 1], ["relaxed", 1.1]] as const;
type Zoom = typeof zoomChoices[number][1];

export const searchChoices = [
  ["excludeHidden", "toggle_exclude_hidden_label"],
  ["excludeSystem", "toggle_exclude_system_label"],
  ["ignorePunctuation", "settings_ignore_punctuation"],
  ["ignoreWhitespace", "settings_ignore_whitespace"],
  ["ignoreDiacritics", "settings_ignore_diacritics"],
] as const;

type TablePreferences = {
  weights: typeof defaultWeights;
  hidden: Column[];
  sort: SortKey[];
};

type Settings = {
  theme: Scheme;
  closeAction: "tray" | "exit";
  language: string;
  zoom: Zoom;
  search: SearchPreferences;
  table: TablePreferences;
};

const storageKey = "preferences";
const defaults: Settings = {
  theme: "system", language: "system", zoom: 1, closeAction: "tray", search: defaultSearch,
  table: { weights: defaultWeights, hidden: [...propertyColumns], sort: defaultSort },
};

function settingsFrom(text: string): Settings {
  const data = JSON.parse(text);
  const search = { ...defaultSearch };
  for (const [key] of searchChoices) search[key] = data.search?.[key] === true;
  const weights = { ...defaultWeights };
  for (const key of baseColumns) {
    const value = data.table?.weights?.[key];
    if (Number.isFinite(value) && value > 0) weights[key] = value;
  }
  const columns: Column[] = [...baseColumns, ...propertyColumns];
  const hidden = Array.isArray(data.table?.hidden)
    ? columns.filter(key => key !== "name" && data.table.hidden.includes(key)) : defaults.table.hidden;
  const sort: SortKey[] = [];
  if (Array.isArray(data.table?.sort)) {
    for (const key of data.table.sort) {
      if ((key?.column === "ext" || (columns.includes(key?.column) && !hidden.includes(key.column))) && !sort.some(item => item.column === key.column))
        sort.push({ column: key.column, descending: key.descending === true });
    }
  }
  return {
    theme: data.theme === "light" || data.theme === "dark" ? data.theme : "system",
    closeAction: data.closeAction === "exit" ? "exit" : "tray",
    language: data.language === "zh-CN" || data.language === "en-US" ? data.language : "system",
    zoom: zoomChoices.find(([, value]) => value === data.zoom)?.[1] ?? defaults.zoom,
    search, table: { weights, hidden, sort: sort.length ? sort : defaultSort },
  };
}

export function windowPreferences() {
  const error = signal("");
  const stored = signal<Settings | null>(null);
  const ready = computed(() => stored() !== null);
  const current = () => stored() ?? defaults;
  const system = Locale.system();
  const language = computed(() => current().language);
  const locale = computed(() => language() === "system" ? system : language());
  const scheme = computed(() => current().theme);
  let saved = defaults;
  effect(() => {
    void Storage.getItem(storageKey).then(text => {
      saved = text === null ? defaults : settingsFrom(text);
      stored.set(saved);
    }).catch(reason => batch(() => {
      error.set(String(reason));
      stored.set(defaults);
    }));
  });
  effect(() => { if (ready()) setColorScheme(scheme()); });
  async function change(patch: Partial<Settings>) {
    const next = { ...current(), ...patch };
    stored.set(next);
    try {
      await Storage.setItem(storageKey, JSON.stringify(next));
      saved = next;
      error.set("");
    } catch (reason) {
      if (current() === next) {
        stored.set(saved);
        error.set(String(reason));
      }
    }
  }

  const search = computed(() => current().search);
  const table = computed(() => current().table);
  function setZoom(zoom: Zoom) {
    if (zoom !== current().zoom) void change({ zoom });
  }
  return {
    ready, language, locale, scheme, search, table, error,
    zoom: computed(() => current().zoom),
    setZoom,
    zoomBy(step: -1 | 0 | 1) {
      if (!step) return setZoom(defaults.zoom);
      const index = zoomChoices.findIndex(([, value]) => value === current().zoom);
      const next = zoomChoices[index + step];
      if (next) setZoom(next[1]);
    },
    closeAction: computed(() => current().closeAction),
    setCloseAction: (closeAction: Settings["closeAction"]) => change({ closeAction }),
    label: (key: string) => Locale.text(locale(), key),
    setScheme: (theme: Scheme) => change({ theme }),
    setLanguage: (language: string) => change({ language }),
    toggle(key: keyof SearchPreferences) {
      void change({ search: { ...search(), [key]: !search()[key] } });
    },
    updateTable(patch: Partial<TablePreferences>) {
      void change({ table: { ...table(), ...patch } });
    },
  };
}

export type WindowPreferences = ReturnType<typeof windowPreferences>;
