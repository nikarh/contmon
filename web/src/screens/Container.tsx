import { Button, Loader, SegmentedControl, Skeleton, Text } from '@mantine/core'
import {
  IconAlertTriangle,
  IconArrowLeft,
  IconCircleCheck,
  IconCircleX,
  IconInfoCircle,
} from '@tabler/icons-react'
import { useMemo, useState } from 'react'

import type {
  ContainerDetail,
  InstanceView,
  Mount,
  Snapshot,
  Verdict,
} from '../api/generated/model'
import type { Range } from '../api/generated/rpc'
import { useArchive, useContainer, useTimeline } from '../api/hooks'
import { EventGrid } from '../components/EventGrid'
import { EventList } from '../components/EventList'
import { useTier } from '../lib/columns'
import { RangePicker } from '../components/Timeline'
import { TimelineBar } from '../components/TimelineBar'
import { ConditionDot, Copyable, Facts, RoleTag, StatusBadge } from '../components/ui'
import { ago, bytes, full, length, shortId, shortImage, when } from '../lib/format'
import { oneOf } from '../lib/oneOf'
import { containerHref, href, navigate } from '../lib/router'
import { useNow } from '../lib/useNow'
import classes from './Container.module.css'
import { cx } from '../lib/cx'

type Tab = 'events' | 'config' | 'images'
const TABS: Tab[] = ['events', 'config', 'images']

export function ContainerScreen({ id, tab }: { id: number; tab: string | null }) {
  const detail = useContainer(id)
  const filter = useMemo(() => ({ container: id }), [id])
  // A list on a phone, the page scrolling; a grid where there is room for its columns.
  const phone = useTier() === 'phone'
  const current: Tab = oneOf(TABS, tab) ? tab : 'events'
  if (detail.isPending) {
    return (
      <div className={classes.loading}>
        <Loader size="sm" />
      </div>
    )
  }
  if (detail.isError) {
    return (
      <div className={classes.screen}>
        <a className={classes.back} href={href('containers')}>
          <IconArrowLeft size={14} /> Containers
        </a>
        <Text c="var(--status-bad)">{detail.error.message}</Text>
      </div>
    )
  }
  const d = detail.data
  return (
    <div className={cx('fill', classes.screen)}>
      <Header detail={d} />
      <Issues detail={d} />
      <Summary detail={d} />
      <ContainerTimeline id={id} />
      <SegmentedControl
        className={classes.tabs}
        value={current}
        onChange={(v) => {
          navigate('container', { id: String(id), tab: v }, true)
        }}
        data={[
          { value: 'events', label: 'Events' },
          { value: 'config', label: 'Configuration' },
          { value: 'images', label: 'Images' },
        ]}
      />
      {current === 'events' &&
        (phone ? (
          <section className="panel">
            <EventList filter={filter} showName={false} />
          </section>
        ) : (
          <EventGrid
            filter={filter}
            showName={false}
            empty={{ title: 'No events', hint: 'Nothing has happened to this container yet.' }}
          />
        ))}
      {current === 'config' && <Configuration current={d.current} />}
      {current === 'images' && <Images detail={d} />}
    </div>
  )
}

function Header({ detail }: { detail: ContainerDetail }) {
  const { row } = detail
  return (
    <header className={classes.header}>
      <a className={classes.back} href={href('containers')}>
        <IconArrowLeft size={14} /> Containers
      </a>
      <div className={classes.titleLine}>
        <ConditionDot condition={row.condition} />
        <h1 className={classes.title}>{row.name}</h1>
        <StatusBadge status={row.status} role={row.role} />
      </div>
      <div className={classes.sub}>
        <RoleTag role={row.role} />
        {row.project !== null && (
          <span>
            {row.project} / {row.service}
          </span>
        )}
        {row.archived && <span>archived</span>}
      </div>
    </header>
  )
}

function Issues({ detail }: { detail: ContainerDetail }) {
  const now = useNow(15_000)
  const { row } = detail
  if (row.issues.length === 0) return null
  // Gone, and not archived yet: the removal can be acknowledged.
  const removed = row.status === 'absent' && !row.archived
  return (
    <section className={classes.issues}>
      {row.issues.map((issue) => (
        <div key={issue.title} className={classes.issue} data-tone={issue.condition}>
          <div className={classes.issueTitle}>
            {issue.title}
            {issue.since !== null && (
              <span className={classes.issueSince}>{ago(issue.since, now)}</span>
            )}
            {removed && issue.title === 'Removed' && <Archive id={row.id} />}
          </div>
          {issue.detail !== null && <div className={classes.issueDetail}>{issue.detail}</div>}
        </div>
      ))}
    </section>
  )
}

function Archive({ id }: { id: number }) {
  const archive = useArchive(id)
  return (
    <Button
      className={classes.issueAction}
      variant="default"
      size="compact-xs"
      loading={archive.isPending}
      title={
        archive.isError
          ? archive.error.message
          : 'The removal was intended: hide it with the archived containers now'
      }
      onClick={() => {
        archive.mutate()
      }}
    >
      {archive.isError ? 'Failed, retry' : 'Archive'}
    </Button>
  )
}

function Summary({ detail }: { detail: ContainerDetail }) {
  const now = useNow(30_000)
  const { row, current } = detail
  const image = current?.image ?? row.image
  const facts: [string, React.ReactNode][] = []
  if (row.status === 'running' || row.status === 'starting' || row.status === 'unhealthy') {
    facts.push([
      'Up',
      row.startedAt === null ? (
        '—'
      ) : (
        <span title={full(row.startedAt)}>{length(now - row.startedAt)}</span>
      ),
    ])
  } else if (row.finishedAt !== null) {
    facts.push([
      'Exited',
      <span key="exited" title={full(row.finishedAt)}>
        {ago(row.finishedAt, now)}
        {row.exitCode === null ? '' : `, code ${String(row.exitCode)}`}
      </span>,
    ])
  }
  facts.push(
    ['Restarts (24h)', row.restarts === 0 ? 'None' : String(row.restarts)],
    ['Health', row.hasHealthcheck ? (row.health ?? '—') : 'No check'],
  )
  if (image) {
    facts.push(
      [
        'Image',
        <span key="image" className="mono">
          {shortImage(image.reference)}
        </span>,
      ],
      ['Version', image.version ?? '—'],
    )
    if (image.created !== null) facts.push(['Built', ago(image.created, now)])
  }
  if (current?.imageInfo) facts.push(['Image size', bytes(current.imageInfo.size)])
  if (row.grade !== null) {
    facts.push([
      'Configuration',
      <a key="grade" className="plain" href={containerHref(row.id, 'config')}>
        Grade {row.grade}
      </a>,
    ])
  }
  facts.push(['Tracked since', when(row.firstSeen, now)])
  if (current)
    facts.push([
      'Container',
      <span key="id" className="mono">
        {shortId(current.id)}
      </span>,
    ])
  return (
    <section className={cx('panel', classes.summary)}>
      <Facts items={facts} />
      {image && (
        <div className={classes.pin}>
          <span className={classes.pinLabel}>Pin this image</span>
          <Copyable value={image.pin} />
        </div>
      )}
      {row.updateAvailable && (
        <div className={classes.pin}>
          <span className={classes.pinLabel}>Pulled, not running</span>
          <Copyable value={row.updateAvailable.pin} />
          {row.updateAvailable.version !== null && <span>{row.updateAvailable.version}</span>}
        </div>
      )}
      {current?.healthOutput != null && row.status === 'unhealthy' && (
        <pre className={classes.output}>{current.healthOutput}</pre>
      )}
    </section>
  )
}

function ContainerTimeline({ id }: { id: number }) {
  const [range, setRange] = useState<Range>('7d')
  const timeline = useTimeline(range)
  const row = timeline.data?.rows.find((r) => r.container === id)
  return (
    <section className={cx('panel', classes.timeline)}>
      <div className={classes.timelineHead}>
        <span className="panel-title">Health over time</span>
        {row?.availability != null && (
          <span className={classes.availability}>{(row.availability / 10).toFixed(1)}% up</span>
        )}
        <RangePicker value={range} onChange={setRange} />
      </div>
      {row !== undefined && timeline.data !== undefined ? (
        <TimelineBar row={row} from={timeline.data.from} bucket={timeline.data.bucket} />
      ) : (
        <Skeleton height={22} radius={2} />
      )}
    </section>
  )
}

const VERDICT_ICONS: Record<Verdict, typeof IconCircleCheck> = {
  pass: IconCircleCheck,
  info: IconInfoCircle,
  warn: IconAlertTriangle,
  fail: IconCircleX,
}

function Configuration({ current }: { current: InstanceView | null }) {
  if (current === null) {
    return (
      <section className={cx('panel', classes.section)}>
        <Text c="var(--ink-dim)">No container: nothing to show.</Text>
      </section>
    )
  }
  const { audit, snapshot } = current
  return (
    <>
      <section className={cx('panel', classes.section)}>
        <div className={classes.auditHead}>
          <span className={classes.grade} data-grade={audit.grade}>
            {audit.grade}
          </span>
          <div>
            <div className={classes.auditTitle}>How it’s configured</div>
            <div className={classes.auditScore}>{audit.score} of 100</div>
          </div>
        </div>
        <ul className={classes.checks}>
          {audit.checks.map((c) => {
            const Icon = VERDICT_ICONS[c.verdict]
            return (
              <li key={c.id} className={classes.check} data-verdict={c.verdict}>
                <Icon size={18} className={classes.checkIcon} />
                <div className={classes.checkText}>
                  <div className={classes.checkTitle}>{c.title}</div>
                  <div className={classes.checkDetail}>{c.detail}</div>
                </div>
              </li>
            )
          })}
        </ul>
      </section>
      <Settings snapshot={snapshot} />
    </>
  )
}

function Table({ title, rows }: { title: string; rows: [string, React.ReactNode][] }) {
  if (rows.length === 0) return null
  return (
    <section className={cx('panel', classes.section)}>
      <div className="panel-title">{title}</div>
      <div className={classes.table}>
        {rows.map(([k, v]) => (
          <div key={k} className={classes.tableRow}>
            <span className={cx('mono', classes.key)}>{k}</span>
            <span className={cx('mono', classes.value)}>{v}</span>
          </div>
        ))}
      </div>
    </section>
  )
}

function mountText(m: Mount): React.ReactNode {
  return (
    <>
      <span className={classes.mountKind}>{m.kind}</span> {m.source}{' '}
      <span className={m.writable ? classes.rw : classes.ro}>{m.writable ? 'rw' : 'ro'}</span>
    </>
  )
}

function Settings({ snapshot: s }: { snapshot: Snapshot }) {
  const fromImage = (path: string) => s.fromImage.includes(path)
  const entries = (o: Partial<Record<string, string>>) =>
    Object.entries(o).map(([k, v]): [string, string] => [k, v ?? ''])
  const general: [string, string][] = [
    ['image', s.image],
    ['user', s.user === '' ? 'root (default)' : s.user],
    ['command', s.command.join(' ') + (fromImage('command') ? '  (image)' : '')],
    ['entrypoint', s.entrypoint.join(' ') + (fromImage('entrypoint') ? '  (image)' : '')],
    ['working dir', s.workingDir],
    ['restart', s.restart],
    ['network mode', s.networkMode],
    ['stop signal', s.stopSignal],
    ['log', s.log],
    ['runtime', s.runtime],
  ]
  const resources: [string, string][] = [
    ['memory', s.memory > 0 ? bytes(s.memory) : 'unlimited'],
    ['memory reservation', s.memoryReservation > 0 ? bytes(s.memoryReservation) : ''],
    ['memory + swap', s.memorySwap > 0 ? bytes(s.memorySwap) : ''],
    ['CPUs', s.nanoCpus > 0 ? String(s.nanoCpus / 1e9) : ''],
    ['CPU set', s.cpuset],
    ['processes', s.pidsLimit > 0 ? String(s.pidsLimit) : 'unlimited'],
    ['shm', s.shmSize > 0 ? bytes(s.shmSize) : ''],
  ]
  const security: [string, string][] = [
    ['read-only', s.readOnly ? 'yes' : 'no'],
    ['privileged', s.privileged ? 'yes' : ''],
    ['cap_drop', s.capDrop.join(' ')],
    ['cap_add', s.capAdd.join(' ')],
    ['security_opt', s.securityOpt.join(' ')],
    ['group_add', s.groupAdd.join(' ')],
    ['userns', s.usernsMode],
    ['pid', s.pidMode],
    ['ipc', s.ipcMode],
  ]
  const nonEmpty = (rows: [string, string][]) => rows.filter(([, v]) => v !== '')
  const health = s.healthcheck
  return (
    <>
      <Table title="General" rows={nonEmpty(general)} />
      <Table title="Resources" rows={nonEmpty(resources)} />
      <Table title="Security" rows={nonEmpty(security)} />
      <Table
        title="Mounts"
        rows={Object.entries(s.mounts).map(([dest, m]) => [dest, mountText(m)])}
      />
      <Table title="Tmpfs" rows={entries(s.tmpfs)} />
      <Table title="Published ports" rows={entries(s.ports)} />
      <Table title="Networks" rows={entries(s.networks).map(([k, v]) => [k, v === '' ? '—' : v])} />
      <Table
        title="Devices"
        rows={[...entries(s.devices), ...s.gpus.map((g): [string, string] => ['gpu', g])]}
      />
      {health && (
        <Table
          title="Health check"
          rows={nonEmpty([
            ['test', health.test.join(' ')],
            ['interval', health.interval > 0 ? `${String(health.interval)}s` : 'default (30s)'],
            ['timeout', health.timeout > 0 ? `${String(health.timeout)}s` : ''],
            ['retries', health.retries > 0 ? String(health.retries) : ''],
            ['start period', health.startPeriod > 0 ? `${String(health.startPeriod)}s` : ''],
          ])}
        />
      )}
      <Table
        title="Environment"
        rows={entries(s.env).map(([k, v]) => [
          k,
          fromImage(`env.${k}`) ? (
            v
          ) : (
            <span
              key={k}
              className={classes.hidden}
              title="Set by the container: only a hash of it is kept"
            >
              set ({v.slice(7, 15)})
            </span>
          ),
        ])}
      />
      <Table title="Labels" rows={entries(s.labels).filter(([k]) => !fromImage(`labels.${k}`))} />
      <Table title="Ulimits" rows={entries(s.ulimits)} />
      <Table title="Sysctls" rows={entries(s.sysctls)} />
      <Table
        title="DNS and hosts"
        rows={nonEmpty([
          ['dns', s.dns.join(' ')],
          ['extra_hosts', s.extraHosts.join(' ')],
        ])}
      />
    </>
  )
}

function Images({ detail }: { detail: ContainerDetail }) {
  const now = useNow(60_000)
  if (detail.history.length === 0) {
    return (
      <section className={cx('panel', classes.section)}>
        <Text c="var(--ink-dim)">No containers recorded.</Text>
      </section>
    )
  }
  return (
    <section className="panel">
      <div className={classes.historyNote}>
        Every container it has had, newest first, with the image it ran. A pin brings exactly that
        image back.
      </div>
      {detail.history.map((c, i) => {
        const previous = detail.history[i + 1]
        const changed = previous !== undefined && previous.image.id !== c.image.id
        return (
          <div
            key={c.id}
            className={classes.history}
            data-current={c.removed === null || undefined}
          >
            <div className={classes.historyTop}>
              <span className="mono">{shortImage(c.image.reference)}</span>
              {c.image.version !== null && (
                <span className={classes.version}>{c.image.version}</span>
              )}
              {changed && <span className={classes.newImage}>new image</span>}
              <span className={classes.historyWhen}>
                {when(c.created, now)}
                {c.removed === null ? ' – now' : ` – ${when(c.removed, now)}`}
              </span>
            </div>
            <Copyable value={c.image.pin} />
            <div className={classes.historyMeta}>
              <span className="mono">{shortId(c.image.id)}</span>
              {c.image.created !== null && <span>built {ago(c.image.created, now)}</span>}
              {c.image.revision !== null && (
                <span className="mono">rev {c.image.revision.slice(0, 12)}</span>
              )}
              {c.restartCount > 0 && <span>{c.restartCount} restarts</span>}
              {c.exitCode !== null && c.removed !== null && <span>exit {c.exitCode}</span>}
            </div>
          </div>
        )
      })}
    </section>
  )
}
