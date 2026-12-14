// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { split } from "nsh";
import {
  DataTable as BaseDataTable,
  type DataTableProps as BaseDataTableProps,
  type DataTableSelection,
} from "nsh/base";

export type { DataTableColumn } from "nsh/base";

export type { DataTableRef } from "nsh/base";

import { mergeClasses } from "../../lib/ui/look";
import { baseChange, type ChangeDetails } from "../../lib/ui/state";
import { dataTableClasses, tableFrame } from "../../lib/ui/table-look";

export type DataTableProps<T = unknown> = Omit<BaseDataTableProps<T>, "onSelectionChange"> & {
  onSelectionChange?: (selection: DataTableSelection | null, details: ChangeDetails) => void;
};

export function DataTable<T>(props: DataTableProps<T>) {
  const [, rest] = split(props, ["classes", "class", "classList", "style", "onSelectionChange"]);
  return (
    <BaseDataTable
      {...rest}
      onSelectionChange={(event) => props.onSelectionChange?.(event.selection, baseChange())}
      classes={mergeClasses(dataTableClasses, props.classes)}
      class={props.class}
      classList={props.classList}
      style={[tableFrame().style, props.style ?? null]}
    />
  );
}
