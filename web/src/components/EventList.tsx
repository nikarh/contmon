import { Button, Loader, Text } from '@mantine/core'
import { IconChevronDown, IconInbox } from '@tabler/icons-react'
import { useWindowVirtualizer } from '@tanstack/react-virtual'
import { useEffect, useState } from 'react'

import type { Change, Event, ImageRef } from '../api/generated/model'
import { useEvents, type EventFilter } from '../api/hooks'
import { full, shortId, shortImage, when } from '../lib/format'
import { KIND_LABELS } from '../lib/labels'
import { containerHref } from '../lib/router'
import { useNow } from '../lib/useNow'
import { Copyable } from './ui'
import classes from './EventList.module.css'
import { cx } from '../lib/cx'

function isImage(value: unknown): value is ImageRef {
  return typeof value === 'object' && value !== null && 'pin' in value && 'id' in value
}

function isChanges(value: unknown): value is Change[] {
  return (
    Array.isArray(value) && value.every((c) => typeof c === 'object' && c !== null && 'path' in c)
  )
}

/** What an event says beyond its message: the images of an update, the changes of a configuration. */
function hasDetails(event: Event): boolean {
  const d = event.data
  if (d === null) return false
  return isImage(d.old) || isChanges(d.changes) || typeof d.output === 'string'
}

function ImageLine({ label, image }: { label: string; image: ImageRef }) {
  return (
    <div className={classes.image}>
      <span className={classes.imageLabel}>{label}</span>
      <div className={classes.imageBody}>
        <div>
          <span className="mono">{shortImage(image.reference)}</span>
          {image.version !== null && <span className={classes.version}>{image.version}</span>}
          <span className={cx('mono', classes.faint)}> {shortId(image.id)}</span>
        </div>
        <Copyable value={image.pin} />
      </div>
    </div>
  )
}

function Details({ event }: { event: Event }) {
  const d = event.data ?? {}
  return (
    <div className={classes.details}>
      {isImage(d.old) && <ImageLine label="Before" image={d.old} />}
      {isImage(d.new) && <ImageLine label="After" image={d.new} />}
      {isImage(d.old) && (
        <Text fz={12} c="var(--ink-faint)">
          To go back, pin the image to the reference before (the digest stays valid in its
          registry).
        </Text>
      )}
      {isChanges(d.changes) && (
        <div className={classes.changes}>
          {d.changes.map((c) => (
            <div key={c.path} className={classes.change}>
              <span className={cx('mono', classes.path)}>{c.path}</span>
              <span className={cx('mono', classes.old)}>{c.old ?? 'unset'}</span>
              <span className={classes.arrow}>→</span>
              <span className={cx('mono', classes.new)}>{c.new ?? 'unset'}</span>
            </div>
          ))}
        </div>
      )}
      {typeof d.output === 'string' && <pre className={classes.output}>{d.output}</pre>}
    </div>
  )
}

export function EventItem({
  event,
  now,
  showName,
}: {
  event: Event
  now: number
  showName: boolean
}) {
  const [open, setOpen] = useState(false)
  const details = hasDetails(event)
  const missed = event.data?.missed === true
  return (
    <article className={classes.event} data-tone={event.severity}>
      <div className={classes.top}>
        <span className={classes.dot} />
        <time
          className={classes.time}
          dateTime={new Date(event.ts).toISOString()}
          title={full(event.ts)}
        >
          {when(event.ts, now)}
        </time>
        {showName && (
          <a className={cx('plain', classes.name)} href={containerHref(event.container)}>
            {event.name === '' ? `#${String(event.container)}` : event.name}
          </a>
        )}
        <span className={classes.kind}>{KIND_LABELS[event.kind]}</span>
        {details && (
          <button
            type="button"
            className={classes.toggle}
            aria-expanded={open}
            onClick={() => {
              setOpen((o) => !o)
            }}
          >
            <IconChevronDown size={16} />
          </button>
        )}
      </div>
      <div className={classes.message}>
        {event.message}
        {missed && (
          <span
            className={classes.missed}
            title="It happened while contmon wasn't watching: the time is Docker's"
          >
            seen afterwards
          </span>
        )}
      </div>
      {open && <Details event={event} />}
    </article>
  )
}

/** How far down the page an element starts, kept current: what is above it (a container's summary, its timeline)
 * loads after it and pushes it down. Its offset from its positioned parent would be off by everything above that. */
function usePageOffset(): [(element: HTMLDivElement | null) => void, number] {
  const [element, setElement] = useState<HTMLDivElement | null>(null)
  const [top, setTop] = useState(0)
  useEffect(() => {
    if (element === null) return undefined
    const measure = () => {
      setTop(Math.round(element.getBoundingClientRect().top + window.scrollY))
    }
    // Fires once at the start too. The page's height changes with whatever above grows or shrinks.
    const observer = new ResizeObserver(measure)
    observer.observe(document.body)
    window.addEventListener('resize', measure)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', measure)
    }
  }, [element])
  return [setElement, top]
}

/** Events, newest first, loaded as the page scrolls; the page itself scrolls (a phone's toolbar hides). With a
 * `limit`, only the latest few. */
export function EventList({
  filter,
  showName = true,
  limit,
}: {
  filter: EventFilter
  showName?: boolean
  limit?: number
}) {
  const query = useEvents(filter)
  const now = useNow(30_000)
  const events = query.data?.pages.flatMap((p) => p.events) ?? []
  const [list, offset] = usePageOffset()
  const virtualizer = useWindowVirtualizer({
    count: events.length,
    estimateSize: () => 64,
    overscan: 8,
    scrollMargin: offset,
    getItemKey: (i) => events[i]?.id ?? i,
  })
  const items = virtualizer.getVirtualItems()
  const last = items.at(-1)
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = query
  useEffect(() => {
    if (
      last !== undefined &&
      last.index >= events.length - 10 &&
      hasNextPage &&
      !isFetchingNextPage
    ) {
      void fetchNextPage()
    }
  }, [last, events.length, hasNextPage, isFetchingNextPage, fetchNextPage])

  if (query.isPending) {
    return (
      <div className={classes.empty}>
        <Loader size="sm" />
      </div>
    )
  }
  if (query.isError) {
    return (
      <div className={classes.empty}>
        <Text fz={14}>Couldn’t load the events: {query.error.message}</Text>
        <Button variant="default" size="xs" onClick={() => void query.refetch()}>
          Try again
        </Button>
      </div>
    )
  }
  if (events.length === 0) {
    return (
      <div className={classes.empty}>
        <IconInbox size={28} stroke={1.5} color="var(--ink-faint)" />
        <Text fw={600}>No events</Text>
      </div>
    )
  }
  if (limit !== undefined) {
    return (
      <div>
        {events.slice(0, limit).map((event) => (
          <EventItem key={event.id} event={event} now={now} showName={showName} />
        ))}
      </div>
    )
  }
  return (
    <div ref={list} className={classes.list} style={{ height: virtualizer.getTotalSize() }}>
      {items.map((item) => {
        const event = events[item.index]
        if (event === undefined) return null
        return (
          <div
            key={item.key}
            data-index={item.index}
            ref={virtualizer.measureElement}
            className={classes.row}
            style={{
              transform: `translateY(${String(item.start - virtualizer.options.scrollMargin)}px)`,
            }}
          >
            <EventItem event={event} now={now} showName={showName} />
          </div>
        )
      })}
      {isFetchingNextPage && (
        <div className={classes.more} style={{ top: virtualizer.getTotalSize() }}>
          <Loader size="xs" />
        </div>
      )}
    </div>
  )
}
