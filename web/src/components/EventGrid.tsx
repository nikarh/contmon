import { Modal } from '@mantine/core'
import type { ICellRendererParams } from 'ag-grid-community'
import { useMemo, useState } from 'react'

import type { Event } from '../api/generated/model'
import { useEvents, type EventFilter } from '../api/hooks'
import { fit, useTier, type Column, type Tier } from '../lib/columns'
import { cx } from '../lib/cx'
import { hasDetails } from '../lib/eventData'
import { full, when } from '../lib/format'
import { KIND_LABELS } from '../lib/labels'
import { containerHref } from '../lib/router'
import { useNow } from '../lib/useNow'
import { Details } from './EventList'
import { PagedGrid, type Empty, type More } from './Grid'
import classes from './EventGrid.module.css'

type Cell = ICellRendererParams<Event>

/** The widest a time gets: one of each month, late in the day (and today's, seconds and all). */
function timeSamples(): string[] {
  const year = new Date().getFullYear()
  return [
    ...Array.from({ length: 12 }, (_, month) =>
      when(new Date(year, month, 28, 23, 58).getTime(), 0),
    ),
    when(Date.now(), Date.now()),
  ]
}

/** A row that stands for one still loading (see PagedGrid): ids of real events are positive. */
function placeholder(index: number): Event {
  return {
    id: -1 - index,
    container: 0,
    name: '',
    containerId: null,
    ts: 0,
    kind: 'started',
    severity: 'info',
    message: '',
    data: null,
  }
}

/** The room the severity's dot takes in front of a cell's text: the dot and the gap after it. */
const DOT = 16

function columns(now: number, showName: boolean, tier: Tier): Column<Event>[] {
  const all: Column<Event>[] = [
    {
      headerName: 'Time',
      colId: 'ts',
      field: 'ts',
      fits: timeSamples(),
      cellClass: classes.time ?? '',
      valueFormatter: ({ value }: { value: number }) => when(value, now),
      tooltip: ({ value }) => full(Number(value)),
    },
    ...(showName
      ? [
          {
            headerName: 'Container',
            colId: 'name',
            pin: true,
            width: 200,
            phone: { width: 150 },
            cellRenderer: ({ data }: Cell) =>
              data && (
                <a className={cx('plain', classes.name)} href={containerHref(data.container)}>
                  {data.name === '' ? `#${String(data.container)}` : data.name}
                </a>
              ),
          } satisfies Column<Event>,
        ]
      : []),
    {
      headerName: 'Kind',
      colId: 'kind',
      width: fit('Kind', Object.values(KIND_LABELS), { tier }) + DOT,
      cellRenderer: ({ data }: Cell) =>
        data && (
          <span className={classes.kind} data-tone={data.severity}>
            <span className={classes.dot} />
            {KIND_LABELS[data.kind]}
          </span>
        ),
    },
    {
      headerName: 'What happened',
      colId: 'message',
      flex: 1,
      minWidth: 280,
      phone: { minWidth: 300 },
      tooltip: ({ data }) => data?.message ?? '',
      cellRenderer: ({ data }: Cell) =>
        data && (
          <>
            {data.message}
            {data.data?.missed === true && <span className={classes.missed}>seen afterwards</span>}
          </>
        ),
    },
  ]
  return all
}

/** Events, newest first, in a grid that loads them as it scrolls; a row opens the event with its details. Current
 * as events come, which are added at the top. For a tablet or a desktop: a phone has them in a list (EventList). */
export function EventGrid({
  filter,
  showName = true,
  empty,
}: {
  filter: EventFilter
  showName?: boolean
  empty: Empty
}) {
  const now = useNow(30_000)
  const tier = useTier()
  const cols = useMemo(() => columns(now, showName, tier), [now, showName, tier])
  const query = useEvents(filter)
  const rows = useMemo(() => query.data?.pages.flatMap((p) => p.events), [query.data])
  const { hasNextPage, isFetchingNextPage, fetchNextPage, refetch } = query
  const more = useMemo<More>(
    () => ({
      has: hasNextPage,
      fetching: isFetchingNextPage,
      fetch: () => void fetchNextPage(),
    }),
    [hasNextPage, isFetchingNextPage, fetchNextPage],
  )
  const [open, setOpen] = useState<Event | null>(null)
  return (
    <>
      <PagedGrid<Event>
        columns={cols}
        placeholder={placeholder}
        rows={rows}
        error={rows === undefined && query.isError ? query.error.message : null}
        onRetry={() => void refetch()}
        more={more}
        empty={empty}
        getRowId={(e) => String(e.id)}
        onRowClick={(event, click) => {
          // The container's name is a link: that goes to the container.
          if (click?.target instanceof Element && click.target.closest('a') !== null) return
          setOpen(event)
        }}
      />
      <Modal
        opened={open !== null}
        onClose={() => {
          setOpen(null)
        }}
        title={open === null ? '' : KIND_LABELS[open.kind]}
        size="lg"
      >
        {open !== null && <EventDetails event={open} showName={showName} />}
      </Modal>
    </>
  )
}

function EventDetails({ event, showName }: { event: Event; showName: boolean }) {
  return (
    <div className={classes.details} data-tone={event.severity}>
      <div className={classes.detailsTop}>
        <span className={classes.dot} />
        <time dateTime={new Date(event.ts).toISOString()}>{full(event.ts)}</time>
        {showName && (
          <a className={cx('plain', classes.name)} href={containerHref(event.container)}>
            {event.name === '' ? `#${String(event.container)}` : event.name}
          </a>
        )}
      </div>
      <div className={classes.message}>
        {event.message}
        {event.data?.missed === true && (
          <span
            className={classes.missed}
            title="It happened while Contmon wasn't watching: the time is Docker's"
          >
            seen afterwards
          </span>
        )}
      </div>
      {hasDetails(event) && <Details event={event} className={classes.flush} />}
    </div>
  )
}
