import { mount, signal } from "nsh";
import { Window } from "nsh/desktop";
import { Locale } from "cairn-native";
import { SourceScopeMenu } from "../src/source-scope-menu";

const opened = signal(false);
const selected = signal<number | null>(null);
const root = "C:\\" + "department\\".repeat(20) + "Documents";
mount(() => <Window id="scope-menu" title="Cairn">
  <SourceScopeMenu open={opened()} onOpenChange={value => opened.set(value)} sources={[{ id: 1, root }]} selected={selected()} label={key => Locale.text("en-US", key)}
    select={id => selected.set(id)} refresh={() => {}} manage={() => {}} />
</Window>);
