import { expect, test } from "nsh/test";
import type { SearchSnapshot } from "cairn-native";
import { SearchRows } from "../../src/search-rows";
import { ResultColumns } from "../../src/result-columns";

test("base columns share the viewport by weight until their minimum widths", () => {
  const layout = new ResultColumns();
  const widths = (room: number) => {
    const { name, path, size, modified } = layout.fit(room).widths;
    return [name, path, size, modified];
  };
  expect(widths(940)).toEqual([310, 360, 110, 160]);
  expect(widths(1880)).toEqual([620, 720, 220, 320]);
  expect(widths(400)).toEqual([168, 112, 84, 132]);
  const [name, path, size, modified] = widths(600);
  expect(size).toBe(84);
  expect(modified).toBe(132);
  expect(Math.round(name + path)).toBe(384);
  expect(Math.round(name / path * 360)).toBe(310);
});

test("resizing trades width with the next visible base column and keeps the new proportions", () => {
  const layout = new ResultColumns(true);
  layout.resize("path", 380, 940);
  const { name, path, size, modified } = layout.fit(940).widths;
  expect([name, path, size, modified]).toEqual([310, 380, 90, 160]);
  expect(layout.fit(1880).widths.size).toBe(180);
  layout.resize("path", 600, 940);
  expect(layout.fit(940).widths.size).toBe(84);
  layout.hidden.set(["path", "created", "length", "author", "tags", "dimensions", "framerate"]);
  layout.order.set(["name", "path", "modified", "size"]);
  expect(layout.neighbor("name")).toBe("modified");
  const before = layout.fit(1068).widths;
  layout.resize("name", before.name - 20, 1068);
  const after = layout.fit(1068).widths;
  expect(Math.round(after.modified - before.modified)).toBe(20);
  expect(Math.round(after.size - before.size)).toBe(0);
});

test("publishes a fetched page as a splice without changing the preceding snapshot", async () => {
  const calls: number[] = [];
  const snapshot = {
    count: 100_000, pageSize: 128, totalSize: null,
    row: (index: number) => ({ name: String(index), path: "", directory: false, icon: "file", snippetCount: 0, size: "0", modified: "", payload: null, binKey: null, created: null, details: null, nameHighlights: [], pathHighlights: [] }),
    load: async (index: number) => { calls.push(index); return true; },
    dispose() {}, [Symbol.dispose]() {},
    preview: () => [],
    indexVersion: "1:1", notice: null, propertyIndexDisabled: false,
  } satisfies SearchSnapshot;
  const rows = new SearchRows(snapshot, message => { throw new Error(message); }, () => { throw new Error("expired"); });
  const before = rows.current();
  expect(before.at(99_999).result).toBe(null);
  expect(before.at(99_998).result).toBe(null);
  await Promise.resolve();
  const after = rows.current();
  expect(calls).toEqual([99_968]);
  expect(after.spliceFrom(before)).toEqual([99_968, 32, 32]);
  expect(before.at(99_999).result).toBe(null);
  expect(after.at(99_999).result?.name).toBe("99999");
  rows.dispose();
});

test("an expired session asks for one fresh query while its cached page stays visible", async () => {
  const calls: number[] = [];
  let refreshes = 0;
  const snapshot = {
    count: 500, pageSize: 128, totalSize: null,
    row: (index: number) => ({ name: String(index), path: "", directory: false, icon: "file", snippetCount: 0, size: "0", modified: "", payload: null, binKey: null, created: null, details: null, nameHighlights: [], pathHighlights: [] }),
    load: async (index: number) => { calls.push(index); return false; },
    dispose() {}, [Symbol.dispose]() {},
    preview: () => [],
    indexVersion: "1:1", notice: null, propertyIndexDisabled: false,
  } satisfies SearchSnapshot;
  const rows = new SearchRows(snapshot, message => { throw new Error(message); }, () => { refreshes++; });
  const source = rows.current();
  source.at(128);
  source.at(256);
  await Promise.resolve();
  expect(source.at(384).result).toBe(null);
  expect(source.at(0).result?.name).toBe("0");
  expect(refreshes).toBe(1);
  expect(calls).toEqual([128, 256]);
  rows.dispose();
});
