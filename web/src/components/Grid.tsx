import {
  CellStyleModule,
  ClientSideRowModelModule,
  ModuleRegistry,
  QuickFilterModule,
  RowStyleModule,
  TooltipModule,
  themeQuartz,
  type ColDef,
  type RowClickedEvent,
} from 'ag-grid-community'
import { AgGridReact } from 'ag-grid-react'
import { useCallback, useMemo } from 'react'

import { columnsFor, gridSpacing, useTier, type Column } from '../lib/columns'
import classes from './Grid.module.css'

ModuleRegistry.registerModules([
  ClientSideRowModelModule,
  QuickFilterModule,
  CellStyleModule,
  RowStyleModule,
  TooltipModule,
])

/** The grids follow the page's own colors (CSS variables), in both schemes. */
const gridTheme = themeQuartz.withParams({
  browserColorScheme: 'inherit',
  backgroundColor: 'var(--surface)',
  foregroundColor: 'var(--ink)',
  headerBackgroundColor: 'var(--surface)',
  headerTextColor: 'var(--ink-faint)',
  headerFontWeight: 650,
  headerFontSize: 12,
  borderColor: 'var(--hairline)',
  rowHoverColor: 'var(--row-hover)',
  accentColor: 'var(--accent)',
  fontFamily: 'inherit',
  fontSize: 13.5,
  rowHeight: 40,
  headerHeight: 38,
  wrapperBorderRadius: 'var(--mantine-radius-md)',
  oddRowBackgroundColor: 'var(--surface)',
  spacing: gridSpacing('desktop'),
})
const phoneGridTheme = gridTheme.withParams({ spacing: gridSpacing('phone') })

/** A grid of rows that are all at hand, sortable by its headers. On a phone every column stays and the grid scrolls
 * sideways. It takes the height its parent (a `.fill` screen) has left. */
export function Grid<T>({
  rows,
  columns,
  filter,
  onRowClick,
  getRowId,
}: {
  rows: T[]
  columns: Column<T>[]
  filter?: string
  onRowClick?: (row: T) => void
  getRowId: (row: T) => string
}) {
  const tier = useTier()
  const columnDefs = useMemo(() => columnsFor(columns, tier), [columns, tier])
  const defaultColDef = useMemo<ColDef<T>>(
    () => ({ sortable: true, resizable: true, suppressMovable: true }),
    [],
  )
  const onClick = useCallback(
    (e: RowClickedEvent<T>) => {
      if (e.data !== undefined) onRowClick?.(e.data)
    },
    [onRowClick],
  )
  return (
    <div className={classes.grid}>
      <AgGridReact<T>
        theme={tier === 'phone' ? phoneGridTheme : gridTheme}
        rowData={rows}
        columnDefs={columnDefs}
        defaultColDef={defaultColDef}
        getRowId={(p) => getRowId(p.data)}
        quickFilterText={filter ?? ''}
        onRowClicked={onClick}
        {...(onRowClick ? { rowStyle: { cursor: 'pointer' } } : {})}
        suppressCellFocus
        animateRows={false}
      />
    </div>
  )
}
