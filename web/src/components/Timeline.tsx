import { SegmentedControl, Skeleton, Text } from '@mantine/core'
import { useState } from 'react'

import type { ContainerRow, Role, TimelineRow } from '../api/generated/model'
import type { Range } from '../api/generated/rpc'
import { useTimeline } from '../api/hooks'
import { CONDITION_RANK } from '../lib/labels'
import { oneOf } from '../lib/oneOf'
import { containerHref } from '../lib/router'
import { TimelineBar } from './TimelineBar'
import { ConditionDot } from './ui'
import classes from './Timeline.module.css'
import { cx } from '../lib/cx'

const RANGES: Range[] = ['24h', '7d', '30d', '90d']

export function RangePicker({ value, onChange }: { value: Range; onChange: (r: Range) => void }) {
  return (
    <SegmentedControl
      size="xs"
      value={value}
      data={RANGES}
      onChange={(v) => {
        if (oneOf(RANGES, v)) onChange(v)
      }}
    />
  )
}

function availability(row: TimelineRow | undefined): string {
  if (row?.availability == null) return '—'
  const pct = row.availability / 10
  return `${pct >= 99.95 || pct === 0 ? pct.toFixed(0) : pct.toFixed(1)}%`
}

/** The health of every container over a period, a bar each, services and one-shots apart, the troubled first. */
export function Timeline({ containers }: { containers: ContainerRow[] }) {
  const [range, setRange] = useState<Range>('24h')
  const timeline = useTimeline(range)
  const rows = new Map(timeline.data?.rows.map((r) => [r.container, r]))
  const group = (role: Role) =>
    containers
      .filter((c) => c.role === role && !c.archived)
      .toSorted(
        (a, b) =>
          CONDITION_RANK[b.condition] - CONDITION_RANK[a.condition] || a.name.localeCompare(b.name),
      )
  const groups: [string, ContainerRow[]][] = [
    ['Services', group('service')],
    ['One-shots', group('oneshot')],
  ]
  return (
    <section className={cx('panel', classes.panel)}>
      <div className={classes.head}>
        <span className="panel-title">Health over time</span>
        <RangePicker value={range} onChange={setRange} />
      </div>
      <Legend />
      {groups.map(
        ([title, list]) =>
          list.length > 0 && (
            <div key={title} className={classes.group}>
              <div className={classes.groupTitle}>{title}</div>
              {list.map((c) => {
                const row = rows.get(c.id)
                return (
                  <div key={c.id} className={classes.row}>
                    <div className={classes.label}>
                      <ConditionDot condition={c.condition} />
                      <a className={cx('plain', classes.name)} href={containerHref(c.id)}>
                        {c.name}
                      </a>
                      <span className={classes.availability}>
                        {c.role === 'service' ? availability(row) : ''}
                      </span>
                    </div>
                    {row !== undefined && timeline.data !== undefined ? (
                      <TimelineBar
                        row={row}
                        from={timeline.data.from}
                        bucket={timeline.data.bucket}
                      />
                    ) : (
                      <Skeleton height={22} radius={2} />
                    )}
                  </div>
                )
              })}
            </div>
          ),
      )}
      {timeline.isError && (
        <Text fz={13} c="var(--status-bad)">
          {timeline.error.message}
        </Text>
      )}
    </section>
  )
}

function Legend() {
  const items: [string, string][] = [
    ['ok', 'Running'],
    ['done', 'Completed'],
    ['warn', 'Degraded'],
    ['bad', 'Failing'],
    ['off', 'Not running'],
    ['unknown', 'Not watched'],
  ]
  return (
    <div className={classes.legend}>
      {items.map(([tone, label]) => (
        <span key={tone} className={classes.legendItem}>
          <span className={classes.swatch} data-tone={tone} />
          {label}
        </span>
      ))}
    </div>
  )
}
