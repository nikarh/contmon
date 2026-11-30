import { Loader, Text } from '@mantine/core'
import { IconCircleCheck } from '@tabler/icons-react'

import type { ContainerRow } from '../api/generated/model'
import { useContainers } from '../api/hooks'
import { EventList } from '../components/EventList'
import { Timeline } from '../components/Timeline'
import { ConditionDot, StatusBadge } from '../components/ui'
import { ago } from '../lib/format'
import { CONDITION_RANK } from '../lib/labels'
import { containerHref, href } from '../lib/router'
import { useNow } from '../lib/useNow'
import classes from './Status.module.css'
import { cx } from '../lib/cx'

function Count({ label, value, tone }: { label: string; value: number; tone: string }) {
  return (
    <div className={classes.count} data-tone={tone} data-zero={value === 0 || undefined}>
      <span className={classes.countValue}>{value}</span>
      <span className={classes.countLabel}>{label}</span>
    </div>
  )
}

function Attention({ rows }: { rows: ContainerRow[] }) {
  const now = useNow(15_000)
  if (rows.length === 0) {
    return (
      <div className={cx('panel', classes.allGood)}>
        <IconCircleCheck size={22} color="var(--status-good)" />
        <div>
          <Text fw={620}>Everything is healthy</Text>
          <Text fz={13} c="var(--ink-dim)">
            No restart loops, failing health checks, crashes or failed one-shots.
          </Text>
        </div>
      </div>
    )
  }
  return (
    <section className="panel">
      <div className={classes.panelHead}>
        <span className="panel-title">Needs attention</span>
      </div>
      {rows.map((c) => {
        const issue = c.issues[0]
        return (
          <a key={c.id} className={cx('plain', classes.issue)} href={containerHref(c.id)}>
            <div className={classes.issueTop}>
              <ConditionDot condition={c.condition} />
              <span className={classes.issueName}>{c.name}</span>
              <StatusBadge status={c.status} role={c.role} />
            </div>
            {issue !== undefined && (
              <div className={classes.issueText}>
                <span className={classes.issueTitle}>{issue.title}</span>
                {issue.detail !== null && (
                  <span className={classes.issueDetail}> · {issue.detail}</span>
                )}
                {issue.since !== null && (
                  <span className={classes.issueSince}> · {ago(issue.since, now)}</span>
                )}
                {c.issues.length > 1 && (
                  <span className={classes.issueMore}> · +{c.issues.length - 1} more</span>
                )}
              </div>
            )}
          </a>
        )
      })}
    </section>
  )
}

export function StatusScreen() {
  const containers = useContainers()
  if (containers.isPending) {
    return (
      <div className={classes.loading}>
        <Loader size="sm" />
      </div>
    )
  }
  if (containers.isError) {
    return <Text c="var(--status-bad)">{containers.error.message}</Text>
  }
  const all = containers.data.filter((c) => !c.archived)
  const by = (cond: string) => all.filter((c) => c.condition === cond).length
  const attention = all
    .filter((c) => c.condition === 'critical' || c.condition === 'warning')
    .toSorted(
      (a, b) =>
        CONDITION_RANK[b.condition] - CONDITION_RANK[a.condition] || a.name.localeCompare(b.name),
    )
  const notices = all.filter((c) => c.condition === 'notice')
  return (
    <div className={classes.screen}>
      <div className={classes.counts}>
        <Count label="Critical" value={by('critical')} tone="critical" />
        <Count label="Warning" value={by('warning')} tone="warning" />
        <Count label="Notice" value={notices.length} tone="notice" />
        <Count label="Healthy" value={by('ok')} tone="ok" />
      </div>
      <Attention rows={attention} />
      {notices.length > 0 && (
        <section className="panel">
          <div className={classes.panelHead}>
            <span className="panel-title">Worth a look</span>
          </div>
          {notices.map((c) => (
            <a key={c.id} className={cx('plain', classes.notice)} href={containerHref(c.id)}>
              <ConditionDot condition="notice" />
              <span className={classes.issueName}>{c.name}</span>
              <span className={classes.noticeText}>{c.issues[0]?.title}</span>
            </a>
          ))}
        </section>
      )}
      <Timeline containers={containers.data} />
      <section className="panel">
        <div className={classes.panelHead}>
          <span className="panel-title">Recent problems and changes</span>
          <a className="panel-link" href={href('events')}>
            All events
          </a>
        </div>
        <EventList filter={{ severities: ['critical', 'warning', 'change', 'good'] }} limit={8} />
      </section>
    </div>
  )
}
