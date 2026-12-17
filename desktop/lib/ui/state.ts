// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { cleanup, inputModality, signal, type Signal } from "nsh";

export type ChangeSource =
  | "mouse"
  | "touch"
  | "pen"
  | "pointer"
  | "keyboard"
  | "virtual"
  | "programmatic"
  | "agent";

export function inputSource(): ChangeSource {
  const modality = inputModality();
  return modality === "keyboard" ? "keyboard" : modality === "pointer" ? "pointer" : "programmatic";
}

export type ChangeDetails<Reason extends string = string> = {
  reason: Reason | "none";
  source?: ChangeSource;
  event?: Event;
  cancel: () => void;
};

export type ChangeReport<Reason extends string = string> = Partial<
  Pick<ChangeDetails<Reason>, "reason" | "source" | "event">
>;

const noCancel = () => {};

export function changeDetails<Reason extends string = string>(
  report: ChangeReport<Reason> = {},
  cancel: () => void = noCancel,
): ChangeDetails<Reason> {
  const reason = report.reason ?? "programmatic";
  const source = report.source ?? (reason === "none" ? undefined : "programmatic");
  return {
    reason: reason as Reason | "none",
    ...(source ? { source } : {}),
    ...(report.event ? { event: report.event } : {}),
    cancel,
  };
}

export function baseChange(event?: Event): ChangeDetails<never> {
  return changeDetails<never>({ reason: "none", ...(event ? { event } : {}) });
}

export type ControllableState<T, Reason extends string = string> = {
  value: () => T;
  setValue: (next: T, details?: ChangeReport<Reason>) => boolean;
};

export function createControllable<T, Reason extends string = string>(options: {
  value?: T;
  defaultValue?: T;
  onValueChange?: (value: T, details: ChangeDetails<Reason>) => void;
}): ControllableState<T, Reason> {
  const own = signal<T>(options.defaultValue as T);
  return {
    value: () => (options.value !== undefined ? options.value : own()),
    setValue: (next, details = {}) => {
      let cancelled = false;
      const reported = changeDetails(details, () => {
        cancelled = true;
      });
      options.onValueChange?.(next, reported);
      const applied = options.value === undefined && !cancelled;
      if (applied) own.set(next);
      return applied;
    },
  };
}

export type OpenState<Reason extends string = string> = {
  open: () => boolean;
  setOpen: (next: boolean, details?: ChangeReport<Reason>) => boolean;
};

export function createOpenState<Reason extends string = string>(options: {
  open?: boolean | null;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean, details: ChangeDetails<Reason>) => void;
}): OpenState<Reason> {
  const state = createControllable<boolean, Reason>({
    get value() {
      return options.open ?? undefined;
    },
    defaultValue: options.defaultOpen ?? false,
    onValueChange: options.onOpenChange,
  });
  return { open: state.value, setOpen: state.setValue };
}

export type Slot<T = unknown> = {
  get: () => T | undefined;
  set: (value: T) => void;
};

export function createSlot<T = unknown>(): Slot<T> {
  let value: T | undefined;
  return {
    get: () => value,
    set: (next) => {
      value = next;
    },
  };
}

export function createReactiveSlot<T = unknown>(): Slot<T> {
  const value = signal<T | undefined>(undefined);
  return {
    get: () => value(),
    set: (next) => {
      value.set(next);
    },
  };
}

export type RegisteredItem = {
  value: string;
  title: string;
  disabled?: boolean;
  group?: string | null;
};

export type ItemRegistry<T extends RegisteredItem> = {
  items: Signal<T[]>;
  register: (item: T) => void;
  unregister: (value: string) => void;
};

export function createItemRegistry<T extends RegisteredItem>(initial: T[] = []): ItemRegistry<T> {
  const items = signal<T[]>(initial);
  const same = (a: T, b: T) =>
    a.value === b.value && a.title === b.title && a.disabled === b.disabled && a.group === b.group;
  return {
    items,
    register: (item) => {
      items.update((list) => {
        const at = list.findIndex((found) => found.value === item.value);
        if (at >= 0 && same(list[at]!, item)) return list;
        const next = list.slice();
        if (at >= 0) next[at] = item;
        else next.push(item);
        return next;
      });
    },
    unregister: (value) => {
      items.update((list) => {
        const at = list.findIndex((found) => found.value === value);
        if (at < 0) return list;
        const next = list.slice();
        next.splice(at, 1);
        return next;
      });
    },
  };
}

const COPIED_FOR = 2000;

interface Copied {
  readonly copied: () => boolean;
  readonly mark: () => void;
}

export function useCopied(): Copied {
  const copied = signal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));
  return {
    copied,
    mark: () => {
      copied.set(true);
      clearTimeout(timer);
      timer = setTimeout(() => copied.set(false), COPIED_FOR);
    },
  };
}
