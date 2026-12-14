// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { DataTableClasses } from "nsh/base";

import {
  control,
  feedback,
  rounded,
  shape,
  stroke,
  surfaceBody,
  surfaceBorderWidth,
  terminal,
} from "./theme";
import { joinClass, lookClasses, strokeWidthClass } from "./look";
import { motionClass } from "./motion";

const sortChosen = `text-muted-foreground opacity-[${feedback.passive.valueOpacity}] selected:text-foreground selected:opacity-100`;

const band = "bg-muted/70 text-muted-foreground";

export const tableFrame = () => {
  const card = surfaceBody("card");
  const look = lookClasses(card.style);
  const corners = lookClasses(rounded(shape.container));
  return {
    class: joinClass(joinClass(look.class, corners.class), "text-card-foreground"),
    style: {
      borderWidth: surfaceBorderWidth(card.style.borderColor as string | undefined),
      ...look.rest,
      ...corners.rest,
    },
  };
};

const listHover = () => lookClasses({ backgroundColor: control("list").hover }).class;

export const dataTableClasses: DataTableClasses = {
  get root() {
    return tableFrame().class;
  },
  header: `${band}`,
  headerCell: "ps-2 pe-1",
  headerContent: "gap-1",
  headerCellSelected: "bg-primary/10",
  headerCellDragging: `opacity-[${feedback.passive.restOpacity}]`,
  groupCell: `${strokeWidthClass("bottom", stroke.hairline)} ${strokeWidthClass("end", stroke.hairline)} border-line px-2`,
  get sortIndicator(): string {
    return `rounded-(--radius-md) text-muted-foreground ${motionClass("colors")} ${feedback.hoverClass} ${feedback.pressClass}`;
  },
  sortAscending: sortChosen,
  sortDescending: sortChosen,
  resizeHandle: terminal
    ? "group-hover:bg-muted-foreground/40 group-active:bg-primary"
    : "bg-line group-hover:bg-primary group-active:bg-primary",
  moveIndicator: "bg-primary",
  row: `${strokeWidthClass("top", stroke.hairline)} border-line`,
  rowOdd: "bg-muted/60",
  get rowHover() {
    return listHover();
  },
  get rowSelected() {
    return control("list").fillClass;
  },
  get rowActive() {
    return listHover();
  },
  cell: "px-2",
  get cellSelected() {
    return control("list").fillClass;
  },
  cellColumnSelected: "bg-primary/8",

  get cellActive() {
    return listHover();
  },
  rowHeader: "text-muted-foreground",
  fixedEdge: "bg-line",
};
