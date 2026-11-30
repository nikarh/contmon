import { ActionIcon, CopyButton, Tooltip } from '@mantine/core'
import { IconCheck, IconCopy } from '@tabler/icons-react'

import type { Condition, Role, Status } from '../api/generated/model'
import { STATUS_LABELS, statusTone } from '../lib/labels'
import classes from './ui.module.css'
import { cx } from '../lib/cx'

export function StatusBadge({ status, role }: { status: Status; role: Role }) {
  return (
    <span className={classes.status} data-tone={statusTone(status, role)}>
      <span className={classes.statusDot} />
      {STATUS_LABELS[status]}
    </span>
  )
}

export function ConditionDot({ condition }: { condition: Condition }) {
  return <span className={classes.conditionDot} data-tone={condition} aria-label={condition} />
}

export function RoleTag({ role }: { role: Role }) {
  return <span className={classes.role}>{role === 'oneshot' ? 'One-shot' : 'Service'}</span>
}

/** A value to copy (an image's pin), with a button that copies it. */
export function Copyable({ value, label }: { value: string; label?: string }) {
  return (
    <span className={classes.copyable}>
      <span className={cx('mono', classes.copyValue)}>{label ?? value}</span>
      <CopyButton value={value} timeout={1500}>
        {({ copied, copy }) => (
          <Tooltip
            label={copied ? 'Copied' : 'Copy'}
            events={{ hover: true, focus: true, touch: false }}
          >
            <ActionIcon size="sm" onClick={copy} aria-label={`Copy ${value}`}>
              {copied ? <IconCheck size={14} /> : <IconCopy size={14} />}
            </ActionIcon>
          </Tooltip>
        )}
      </CopyButton>
    </span>
  )
}

/** Key/value facts, two columns on a phone already. */
export function Facts({ items }: { items: [string, React.ReactNode][] }) {
  return (
    <dl className={classes.facts}>
      {items.map(([key, value]) => (
        <div key={key} className={classes.fact}>
          <dt>{key}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  )
}
