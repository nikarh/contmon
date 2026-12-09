import { Button, Skeleton, Text } from '@mantine/core'
import { IconAlertTriangle, IconInbox } from '@tabler/icons-react'
import {
  CellStyleModule,
  ClientSideRowModelModule,
  ModuleRegistry,
  QuickFilterModule,
  RowApiModule,
  RowStyleModule,
  TooltipModule,
  themeQuartz,
  type ColDef,
  type GridApi,
  type GridReadyEvent,
  type ICellRendererParams,
  type RowClickedEvent,
} from 'ag-grid-community'
import { AgGridReact } from 'ag-grid-react'
import { useCallback, useEffect, useMemo, useRef, type ReactNode } from 'react'

import { columnsFor, gridSpacing, useTier, type Column } from '../lib/columns'
import classes from './Grid.module.css'

ModuleRegistry.registerModules([
  ClientSideRowModelModule,
  QuickFilterModule,
  CellStyleModule,
  // getLastDisplayedRowIndex and getDisplayedRowCount, for PagedGrid.
  RowApiModule,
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
 * sideways. It is a screen tall on a phone, and takes what its screen (a .fill one) leaves on a desktop (see
 * Grid.module.css). */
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

/** What a grid shows when there are no rows: a title, and a hint (what to change, or why it's empty). */
export interface Empty {
  title: string
  hint?: ReactNode
}

/** Where a grid's rows are not all at hand: whether there are more, whether they are being fetched, and how. */
export interface More {
  has: boolean
  fetching: boolean
  fetch: () => void
}

/** Rows shown before the first page is in: as many as a tall window shows. */
const PLACEHOLDER_ROWS = 30
/** Rows shown at the end while the next page is fetched. */
const FETCHING_ROWS = 3
/** How close to the last row the grid gets before the next page is fetched. */
const AHEAD = 30

/** A grid of rows that come a page at a time, in the order given, the next page fetched as the grid is scrolled
 * near its end (`more`). Until the first page is in (`rows` undefined), its rows are placeholders in the real
 * columns, so nothing moves when the rows come; then the rows, what `empty` says, or the first page's `error`, with
 * a retry. While the next page is fetched, a few placeholder rows end it. On a phone every column stays and the grid
 * scrolls sideways. Sized as `Grid` is. */
export function PagedGrid<T extends object>({
  columns,
  placeholder,
  rows,
  error,
  onRetry,
  more,
  empty,
  onRowClick,
  getRowId,
}: {
  columns: Column<T>[]
  /** A row that stands for one still loading (its cells are bars): one of each index given. Of a stable function. */
  placeholder: (index: number) => T
  rows: T[] | undefined
  error: string | null
  onRetry: () => void
  more: More
  empty: Empty
  onRowClick?: (row: T, event: Event | null) => void
  getRowId: (row: T) => string
}) {
  const api = useRef<GridApi<T> | null>(null)
  const moreRef = useRef(more)
  // The rows that stand for those still loading, and which they are.
  const fakes = useMemo(() => {
    const all = Array.from({ length: PLACEHOLDER_ROWS }, (_, i) => placeholder(i))
    return { all, set: new WeakSet(all) }
  }, [placeholder])
  const isPlaceholder = useCallback(
    (row: T | undefined) => row !== undefined && fakes.set.has(row),
    [fakes],
  )

  // The next page, when the last rows shown are close to the end.
  const ahead = useCallback(() => {
    const grid = api.current
    const { has, fetching, fetch } = moreRef.current
    if (grid === null || !has || fetching) return
    if (grid.getLastDisplayedRowIndex() >= grid.getDisplayedRowCount() - AHEAD) fetch()
  }, [])
  useEffect(() => {
    moreRef.current = more
    // A page that came may not fill the grid, and one that failed is tried again.
    ahead()
  }, [more, ahead])

  const onReady = useCallback((e: GridReadyEvent<T>) => {
    api.current = e.api
  }, [])

  const onClick = useCallback(
    (e: RowClickedEvent<T>) => {
      if (e.data !== undefined && !isPlaceholder(e.data)) onRowClick?.(e.data, e.event ?? null)
    },
    [onRowClick, isPlaceholder],
  )

  const tier = useTier()
  const defaultColDef = useMemo<ColDef<T>>(
    () => ({ sortable: false, resizable: true, suppressMovable: true }),
    [],
  )
  // A placeholder's cells are bars, without a tooltip. columnsFor made these objects: they are this grid's to change.
  const columnDefs = useMemo(
    () =>
      columnsFor(columns, tier).map((c) => {
        const own = c.cellRendererSelector
        c.cellRendererSelector = (p: ICellRendererParams<T>) =>
          isPlaceholder(p.data) ? { component: PlaceholderCell } : own?.(p)
        const tooltip = c.tooltip
        if (typeof tooltip === 'function') {
          c.tooltip = (p) => {
            if (isPlaceholder(p.data)) return undefined
            const text: unknown = tooltip(p)
            return typeof text === 'string' ? text : undefined
          }
        }
        return c
      }),
    [columns, tier, isPlaceholder],
  )
  const rowData = useMemo(() => {
    if (rows === undefined) return error === null ? fakes.all : []
    return more.fetching ? [...rows, ...fakes.all.slice(0, FETCHING_ROWS)] : rows
  }, [rows, error, more.fetching, fakes])

  return (
    <div className={classes.grid}>
      <AgGridReact<T>
        theme={tier === 'phone' ? phoneGridTheme : gridTheme}
        columnDefs={columnDefs}
        defaultColDef={defaultColDef}
        rowData={rowData}
        getRowId={(p) => getRowId(p.data)}
        onGridReady={onReady}
        onBodyScroll={ahead}
        onRowClicked={onClick}
        {...(onRowClick ? { rowStyle: { cursor: 'pointer' } } : {})}
        suppressCellFocus
        suppressNoRowsOverlay
        animateRows={false}
      />
      {rows !== undefined && rows.length === 0 && !more.has && (
        <div className={classes.overlay}>
          <div className={classes.message}>
            <IconInbox size={28} stroke={1.5} className={classes.icon} />
            <Text fw={620} fz={15}>
              {empty.title}
            </Text>
            {empty.hint !== undefined && (
              <Text fz={13} c="var(--ink-dim)" maw={360}>
                {empty.hint}
              </Text>
            )}
          </div>
        </div>
      )}
      {rows === undefined && error !== null && (
        <div className={classes.overlay}>
          <div className={classes.message}>
            <IconAlertTriangle size={28} stroke={1.5} color="var(--status-bad)" />
            <Text fw={620} fz={15}>
              Couldn’t load this
            </Text>
            <Text fz={13} c="var(--ink-dim)" maw={420} style={{ overflowWrap: 'anywhere' }}>
              {error}
            </Text>
            <Button variant="default" size="xs" mt={4} onClick={onRetry}>
              Try again
            </Button>
          </div>
        </div>
      )}
    </div>
  )
}

/** A cell of a row still loading: a bar of a width that varies from row to row and column to column, as text
 * does. */
function PlaceholderCell<T>({ node, column, colDef }: ICellRendererParams<T>) {
  const row = node.rowIndex ?? 0
  const id = column?.getColId() ?? ''
  let col = 7
  for (const c of id) col = (col * 31 + (c.codePointAt(0) ?? 0)) % 997
  return (
    <div className={classes.placeholder} data-end={colDef?.type === 'rightAligned' || undefined}>
      <Skeleton height={9} radius="xl" width={`${String(40 + ((row * 7 + col * 13) % 45))}%`} />
    </div>
  )
}
