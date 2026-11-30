import { useState, type PointerEvent } from 'react'

import type { TimelineRow } from '../api/generated/model'
import { CLASS_LABELS } from '../lib/labels'
import classes from './TimelineBar.module.css'

const span = new Intl.DateTimeFormat(undefined, {
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
})
const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' })

function bucketLabel(start: number, width: number): string {
  if (width >= 86_400_000) return day.format(start)
  const end = new Date(start + width)
  return `${span.format(start)}–${end.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}`
}

/** A tracked container's status over a period, a bucket per segment, colored by the worst it went through. Pointing
 * at (or tapping) a bucket says when it was and how it went. */
export function TimelineBar({
  row,
  from,
  bucket,
}: {
  row: TimelineRow
  from: number
  bucket: number
}) {
  const [hovered, setHovered] = useState<number | null>(null)
  const count = row.buckets.length
  const pick = (e: PointerEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect()
    const index = Math.floor(((e.clientX - rect.left) / rect.width) * count)
    setHovered(Math.min(count - 1, Math.max(0, index)))
  }
  const cls = hovered === null ? null : row.buckets[hovered]
  const up = hovered === null ? null : row.up[hovered]
  return (
    <div
      className={classes.bar}
      style={{ gridTemplateColumns: `repeat(${String(count)}, 1fr)` }}
      onPointerMove={pick}
      onPointerDown={pick}
      onPointerLeave={() => {
        setHovered(null)
      }}
      role="img"
      aria-label={
        row.availability === null
          ? 'No data'
          : `${(row.availability / 10).toFixed(1)}% available over the period`
      }
    >
      {row.buckets.map((c, i) => (
        <span
          // The buckets are positions on the bar, not items: they never move.
          // oxlint-disable-next-line react/no-array-index-key
          key={i}
          className={classes.bucket}
          data-tone={c}
          data-hovered={hovered === i || undefined}
        />
      ))}
      {hovered !== null && cls !== undefined && cls !== null && (
        <div
          className={classes.tip}
          style={{
            left: `${String(((hovered + 0.5) / count) * 100)}%`,
            transform: `translateX(${String(-((hovered + 0.5) / count) * 100)}%)`,
          }}
        >
          <span className={classes.tipWhen}>{bucketLabel(from + hovered * bucket, bucket)}</span>
          <span className={classes.tipClass} data-tone={cls}>
            {CLASS_LABELS[cls]}
          </span>
          {up !== null && up !== undefined && up < 1000 && (
            <span className={classes.tipUp}>{(up / 10).toFixed(1)}% up</span>
          )}
        </div>
      )}
    </div>
  )
}
