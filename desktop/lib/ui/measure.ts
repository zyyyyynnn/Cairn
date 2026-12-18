// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { Signal, ViewRef } from "nsh";
import { signal } from "nsh";

type MeasureBounds = {
  width: number;
  height: number;
  pagePosition?: { x: number; y: number };
};

export interface Measure {
  readonly width: Signal<number | undefined>;
  readonly height: Signal<number | undefined>;
  readonly pageX: Signal<number | undefined>;
  readonly pageY: Signal<number | undefined>;
  set(bounds: MeasureBounds | null | undefined): void;
  measure(view: ViewRef | null | undefined): Promise<MeasureBounds | undefined>;
}

export function createMeasure(): Measure {
  const width = signal<number | undefined>(undefined);
  const height = signal<number | undefined>(undefined);
  const pageX = signal<number | undefined>(undefined);
  const pageY = signal<number | undefined>(undefined);

  const set = (bounds: MeasureBounds | null | undefined) => {
    if (!bounds) return;
    if (width() !== bounds.width) width.set(bounds.width);
    if (height() !== bounds.height) height.set(bounds.height);
    const position = bounds.pagePosition;
    if (!position) return;
    if (pageX() !== position.x) pageX.set(position.x);
    if (pageY() !== position.y) pageY.set(position.y);
  };

  const measure = async (view: ViewRef | null | undefined): Promise<MeasureBounds | undefined> => {
    if (!view) return undefined;
    const box = await view.measure();
    if (!box) return undefined;
    const bounds: MeasureBounds = {
      width: box.bounds.size.width,
      height: box.bounds.size.height,
      pagePosition: { x: box.pagePosition.x, y: box.pagePosition.y },
    };
    set(bounds);
    return bounds;
  };

  return { width, height, pageX, pageY, set, measure };
}
