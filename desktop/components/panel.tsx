import { cleanup, signal, Text, View, type JSX, type ViewStyle } from "nsh";
import { Button } from "./ui/button";
import { Dialog, DialogContent } from "./ui/dialog";

export function Panel(props: {
  name: string; width: number; close: () => void; onOpen?: () => void; locked?: boolean; style?: ViewStyle; boxStyle?: ViewStyle; children?: JSX.Element;
}) {
  return <Dialog open onOpen={props.onOpen} onOpenChange={open => { if (!open && !props.locked) props.close(); }}>
    <DialogContent accessibilityLabel={props.name} backdropTestID="panel-backdrop" width={props.width} scroll={false}
      closeOnEscape={!props.locked} closeOnBackdropPress={!props.locked}
      boxStyle={props.boxStyle}
      style={{ padding: 0, overflow: "hidden", ...props.style }}>{props.children}</DialogContent>
  </Dialog>;
}

export type Confirmation = {
  title: string;
  description: string;
  action: string;
  destructive: boolean;
  apply: () => Promise<void>;
};

export function ConfirmationPanel(props: { request: Confirmation; cancel: string; close: () => void }) {
  const state = signal<"ready" | "running" | "closed" | { error: string }>("ready");
  cleanup(() => state.set("closed"));
  const running = () => state() === "running";
  const failure = () => {
    const value = state();
    return typeof value === "object" ? value.error : "";
  };
  async function apply() {
    if (running() || state() === "closed") return;
    state.set("running");
    try {
      await props.request.apply();
      if (state() === "running") props.close();
    } catch (error) {
      if (state() === "running") state.set({ error: String(error) });
    }
  }
  return <Panel name={props.request.title} width={360} close={props.close} locked={running()}>
    <View class="p-4 gap-2" testID="confirmation">
      <Text class="text-sm font-semibold text-foreground" style={{ numberOfLines: 2, textOverflow: "ellipsis-middle" }}
        accessibilityLabel={props.request.title}>{props.request.title}</Text>
      <Text class="text-muted-foreground" style={{ fontSize: 13, lineHeight: 18 }}>{props.request.description}</Text>
      <If when={failure()}><Text testID="confirm-error" role="alert" class="text-xs text-destructive">{failure()}</Text></If>
      <View class="flex-row-reverse items-center gap-2 pt-2">
        <Button testID="confirm-action" size="sm" variant={props.request.destructive ? "destructive" : "default"}
          pending={running()} onPress={apply}>{props.request.action}</Button>
        <Button testID="confirm-cancel" size="sm" variant="secondary"
          disabled={running()}
          onPress={props.close}>{props.cancel}</Button>
      </View>
    </View>
  </Panel>;
}
