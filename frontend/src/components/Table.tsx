import type { ReactNode } from "react";

export interface Column<T> {
  key: string;
  header: ReactNode;
  cell: (row: T) => ReactNode;
  /** Header text used as the label when rows stack on narrow screens. */
  label: string;
  className?: string;
  /** Marks the cell that names the row (rendered as <th scope="row">). */
  rowHeader?: boolean;
}

export interface TableProps<T> {
  caption: ReactNode;
  captionHidden?: boolean;
  columns: readonly Column<T>[];
  rows: readonly T[];
  rowKey: (row: T) => string;
  /** Extra class per row, e.g. to mark unreviewed rows. */
  rowClassName?: (row: T) => string | undefined;
}

/**
 * Semantic table. Below 720px each row becomes a stacked card, with the
 * column label shown before each value (see components.css).
 */
export function Table<T>({
  caption,
  captionHidden = false,
  columns,
  rows,
  rowKey,
  rowClassName,
}: TableProps<T>) {
  return (
    <div className="table-wrap">
      <table className="table table-stack">
        <caption className={captionHidden ? "visually-hidden" : "table-caption"}>{caption}</caption>
        <thead>
          <tr>
            {columns.map((c) => (
              <th key={c.key} scope="col" className={c.className}>
                {c.header}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={rowKey(row)} className={rowClassName?.(row)}>
              {columns.map((c) =>
                c.rowHeader ? (
                  <th key={c.key} scope="row" data-label={c.label} className={c.className}>
                    {c.cell(row)}
                  </th>
                ) : (
                  <td key={c.key} data-label={c.label} className={c.className}>
                    {c.cell(row)}
                  </td>
                ),
              )}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
