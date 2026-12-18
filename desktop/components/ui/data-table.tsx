// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import { split } from "nsh";
import {
  DataTable as BaseDataTable,
  type DataTableClasses,
  type DataTableProps as BaseDataTableProps,
  type DataTableSelection,
} from "nsh/base";

import { joinClass, mergeClasses } from "../../lib/ui/look";
import { tabularNumerals } from "../../lib/ui/numerals";
import { baseChange, type ChangeDetails } from "../../lib/ui/state";
import { dataTableClasses, tableFrame } from "../../lib/ui/table-look";

export type { DataTableColumn } from "nsh/base";

export type { DataTableSort } from "nsh/base";

export type { DataTableSelection } from "nsh/base";

export type { DataTablePress } from "nsh/base";

export type { DataTableColumnPress } from "nsh/base";

export type { DataTableRef } from "nsh/base";

export type DataTableProps<T = unknown> = Omit<BaseDataTableProps<T>, "onSelectionChange"> & {
  onSelectionChange?: (selection: DataTableSelection | null, details: ChangeDetails) => void;
};

export type { DataTableClasses };

function withTabularNumericColumns<T>(columns: DataTableProps<T>["columns"]) {
  if (!columns) return columns;
  return columns.map((column) =>
    column.align === "end"
      ? {
          ...column,
          cellClass: joinClass(tabularNumerals, column.cellClass),
          headerClass: joinClass(tabularNumerals, column.headerClass),
        }
      : column,
  );
}

export function DataTable<T>(props: DataTableProps<T>) {
  const [, rest] = split(props, ["classes", "class", "classList", "style", "onSelectionChange"]);
  return (
    <BaseDataTable
      {...rest}
      columns={withTabularNumericColumns(props.columns)}
      onSelectionChange={(event) => props.onSelectionChange?.(event.selection, baseChange())}
      classes={mergeClasses(dataTableClasses, props.classes)}
      class={props.class}
      classList={props.classList}
      style={[tableFrame().style, props.style ?? null]}
    />
  );
}
