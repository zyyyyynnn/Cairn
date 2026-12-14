import { signal } from "nsh";

export type ChangeSource =
  | "mouse"
  | "touch"
  | "pen"
  | "keyboard"
  | "virtual"
  | "programmatic"
  | "agent";

export type ChangeDetails<Reason extends string = string> = {
  reason: Reason | "none";
  source?: ChangeSource;
  event?: Event;
};

export function baseChange(event?: Event): ChangeDetails<never> {
  return { reason: "none", ...(event ? { event } : {}) };
}

export type ControllableState<T, Reason extends string = string> = {
  value: () => T;
  setValue: (next: T, details?: Partial<ChangeDetails<Reason>>) => void;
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
      if (options.value === undefined) own.set(next);
      const reason = (details.reason ?? "programmatic") as Reason;

      const source = details.source ?? (reason === "none" ? undefined : "programmatic");
      options.onValueChange?.(next, {
        reason,
        ...(source ? { source } : {}),
        ...(details.event ? { event: details.event } : {}),
      });
    },
  };
}

export type OpenState<Reason extends string = string> = {
  open: () => boolean;
  setOpen: (next: boolean, details?: Partial<ChangeDetails<Reason>>) => void;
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
