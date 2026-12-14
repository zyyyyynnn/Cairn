import { signal, type ReadonlyListSource } from "nsh";
import type { BinMatches, ContentSnippet, SearchSnapshot } from "cairn-native";

export type VisibleRow = { index: number; result: ReturnType<SearchSnapshot["row"]> };

export interface ResultRows {
  current(): ReadonlyListSource<VisibleRow>;
  readonly propertyIndexDisabled?: boolean;
  readonly indexVersion?: string | null;
  readonly totalSize: string | null;
  preview?(index: number): ContentSnippet[];
  /** Reads the cache without requesting a page. */
  peek(index: number): VisibleRow["result"];
  /** Up to `limit` cached indices in ascending order. */
  loadedIndices(limit: number): number[];
  readonly loadedCount: number;
  /** Sorted, merged cache ranges `[start, end)`. */
  loadedRanges(): { start: number; end: number }[];
  dispose(): void;
}

export function binRows(matches: BinMatches): ResultRows {
  const source: ReadonlyListSource<VisibleRow> = {
    length: matches.count,
    at: index => ({ index, result: matches.row(index) }),
  };
  return { current: () => source, totalSize: matches.totalSize, peek: index => matches.row(index),
    loadedIndices: limit => Array.from({ length: Math.min(limit, matches.count) }, (_, index) => index),
    loadedCount: matches.count, loadedRanges: () => matches.count ? [{ start: 0, end: matches.count }] : [],
    dispose: () => matches.dispose() };
}

class RowSource implements ReadonlyListSource<VisibleRow> {
  constructor(
    readonly length: number,
    readonly revision: number,
    private owner: SearchRows,
    private changedPage?: number,
  ) {}

  at(index: number): VisibleRow {
    return this.owner.read(index, this.revision);
  }

  spliceFrom(previous: readonly VisibleRow[] | ReadonlyListSource<VisibleRow>): readonly [number, number, number] | undefined {
    if (!(previous instanceof RowSource) || previous.owner !== this.owner ||
        previous.revision + 1 !== this.revision || this.changedPage === undefined) return undefined;
    const start = this.changedPage * this.owner.pageSize;
    const size = Math.min(this.owner.pageSize, this.length - start);
    return [start, size, size] as const;
  }
}

export class SearchRows {
  readonly propertyIndexDisabled;
  readonly indexVersion;
  readonly pageSize: number;
  readonly totalSize;
  readonly current;
  private readonly available = new Map([[0, 0]]);
  private readonly pending = new Set<number>();
  private revision = 0;
  private state: "active" | "expired" | "disposed" = "active";

  constructor(private snapshot: SearchSnapshot, private onError: (message: string) => void, private onExpired: () => void) {
    this.indexVersion = snapshot.indexVersion;
    this.propertyIndexDisabled = snapshot.propertyIndexDisabled;
    this.pageSize = snapshot.pageSize;
    this.totalSize = snapshot.totalSize;
    this.current = signal(new RowSource(snapshot.count, this.revision, this));
  }

  get expired() { return this.state === "expired"; }

  async prepareViewport(start: number, end: number) {
    const count = this.snapshot.count;
    const first = Math.max(1, Math.floor(Math.min(start, count - 1) / this.pageSize));
    for (let page = first; page * this.pageSize < Math.min(count, end); page++) {
      if (!await this.snapshot.load(page * this.pageSize)) return false;
      this.available.set(page, 0);
    }
    return true;
  }

  read(index: number, revision: number): VisibleRow {
    if (this.state === "disposed") return { index, result: null };
    const page = Math.floor(index / this.pageSize);
    const version = this.available.get(page);
    if (version !== undefined && version <= revision) return { index, result: this.snapshot.row(index) };
    if (this.state === "active" && version === undefined && !this.pending.has(page)) void this.load(page);
    return { index, result: null };
  }

  private async load(page: number) {
    this.pending.add(page);
    try {
      const available = await this.snapshot.load(page * this.pageSize);
      if (this.state !== "active") return;
      if (!available) {
        this.state = "expired";
        this.onExpired();
        return;
      }
      this.available.set(page, ++this.revision);
      this.current.set(new RowSource(this.snapshot.count, this.revision, this, page));
    } catch (error) {
      if (this.state === "active") this.onError(String(error));
    } finally {
      this.pending.delete(page);
      if (this.state === "disposed" && !this.pending.size) this.snapshot.dispose();
    }
  }

  preview(index: number) {
    return this.state === "disposed" ? [] : this.snapshot.preview(index);
  }

  peek(index: number): VisibleRow["result"] {
    if (this.state === "disposed") return null;
    const page = Math.floor(index / this.pageSize);
    const version = this.available.get(page);
    if (version === undefined || version > this.revision) return null;
    return this.snapshot.row(index);
  }

  loadedIndices(limit: number): number[] {
    const indices: number[] = [];
    for (const page of [...this.available.keys()].sort((a, b) => a - b)) {
      if (this.available.get(page)! > this.revision) continue;
      const start = page * this.pageSize;
      const end = Math.min(start + this.pageSize, this.snapshot.count);
      for (let index = start; index < end && indices.length < limit; index++) indices.push(index);
      if (indices.length >= limit) break;
    }
    return indices;
  }

  get loadedCount(): number {
    let count = 0;
    for (const page of this.available.keys()) {
      if (this.available.get(page)! > this.revision) continue;
      count += Math.max(0, Math.min(this.pageSize, this.snapshot.count - page * this.pageSize));
    }
    return count;
  }

  loadedRanges(): { start: number; end: number }[] {
    if (this.state === "disposed") return [];
    const ranges: { start: number; end: number }[] = [];
    for (const page of [...this.available.keys()].sort((a, b) => a - b)) {
      if (this.available.get(page)! > this.revision) continue;
      const start = page * this.pageSize;
      const end = Math.min(start + this.pageSize, this.snapshot.count);
      const last = ranges[ranges.length - 1];
      if (last && last.end === start) last.end = end; else ranges.push({ start, end });
    }
    return ranges;
  }

  dispose() {
    if (this.state === "disposed") return;
    this.state = "disposed";
    if (!this.pending.size) this.snapshot.dispose();
  }
}
