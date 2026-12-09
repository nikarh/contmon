import { Chip, MultiSelect } from '@mantine/core'
import { useMemo, useState } from 'react'

import type { Kind, Severity } from '../api/generated/model'
import { EventGrid } from '../components/EventGrid'
import { EventList } from '../components/EventList'
import { useTier } from '../lib/columns'
import { cx } from '../lib/cx'
import { KIND_LABELS, KINDS, SEVERITIES, SEVERITY_LABELS } from '../lib/labels'
import { oneOf } from '../lib/oneOf'
import classes from './Events.module.css'

export function EventsScreen() {
  const [severities, setSeverities] = useState<Severity[]>([])
  const [kinds, setKinds] = useState<Kind[]>([])
  const filter = useMemo(() => ({ severities, kinds }), [severities, kinds])
  // A list on a phone, the page scrolling; a grid where there is room for its columns.
  const phone = useTier() === 'phone'
  return (
    <div className={cx('fill', classes.screen)}>
      <div className={classes.filters}>
        <Chip.Group
          multiple
          value={severities}
          onChange={(v) => {
            setSeverities(v.filter((s) => oneOf(SEVERITIES, s)))
          }}
        >
          <div className={classes.chips}>
            {SEVERITIES.map((s) => (
              <Chip key={s} value={s} size="xs" variant="outline">
                {SEVERITY_LABELS[s]}
              </Chip>
            ))}
          </div>
        </Chip.Group>
        <MultiSelect
          className={classes.kinds}
          placeholder={kinds.length === 0 ? 'All kinds' : undefined}
          data={KINDS.map((k) => ({ value: k, label: KIND_LABELS[k] }))}
          value={kinds}
          onChange={(v) => {
            setKinds(v.filter((k) => oneOf(KINDS, k)))
          }}
          clearable
          size="sm"
        />
      </div>
      {phone ? (
        <section className="panel">
          <EventList filter={filter} />
        </section>
      ) : (
        <EventGrid
          filter={filter}
          empty={
            severities.length === 0 && kinds.length === 0
              ? {
                  title: 'No events yet',
                  hint: 'What happens to the containers (starts, exits, updates, changes) shows up here.',
                }
              : { title: 'No events', hint: 'None match the filters.' }
          }
        />
      )}
    </div>
  )
}
