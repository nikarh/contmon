import { Chip, MultiSelect } from '@mantine/core'
import { useState } from 'react'

import type { Kind, Severity } from '../api/generated/model'
import { EventList } from '../components/EventList'
import { KIND_LABELS, KINDS, SEVERITIES, SEVERITY_LABELS } from '../lib/labels'
import { oneOf } from '../lib/oneOf'
import classes from './Events.module.css'

export function EventsScreen() {
  const [severities, setSeverities] = useState<Severity[]>([])
  const [kinds, setKinds] = useState<Kind[]>([])
  return (
    <div className={classes.screen}>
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
      <section className="panel">
        <EventList filter={{ severities, kinds }} />
      </section>
    </div>
  )
}
