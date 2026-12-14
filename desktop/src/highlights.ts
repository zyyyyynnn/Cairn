export interface HighlightSegment { text: string; match: boolean }

/** Match ranges are half-open and measured in Unicode code points. */
export function highlightSegments(text: string, ranges: readonly { start: number; end: number }[] | undefined): HighlightSegment[] {
  if (!ranges?.length) return text ? [{ text, match: false }] : [];
  const chars = Array.from(text);
  if (!chars.length) return [];
  const merged: { start: number; end: number }[] = [];
  for (const range of ranges.filter(r => r.start < r.end && r.end <= chars.length).sort((a, b) => a.start - b.start)) {
    const last = merged[merged.length - 1];
    if (last && range.start <= last.end) last.end = Math.max(last.end, range.end);
    else merged.push({ ...range });
  }
  const segments: HighlightSegment[] = [];
  let cursor = 0;
  for (const range of merged) {
    if (range.start > cursor) segments.push({ text: chars.slice(cursor, range.start).join(""), match: false });
    segments.push({ text: chars.slice(range.start, range.end).join(""), match: true });
    cursor = range.end;
  }
  if (cursor < chars.length) segments.push({ text: chars.slice(cursor).join(""), match: false });
  return segments.length ? segments : [{ text, match: false }];
}
