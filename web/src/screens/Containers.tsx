import { Chip, SegmentedControl, TextInput } from '@mantine/core'
import { IconSearch } from '@tabler/icons-react'
import type { ICellRendererParams } from 'ag-grid-community'
import { useState } from 'react'

import type { ContainerRow } from '../api/generated/model'
import { useContainers } from '../api/hooks'
import { Grid } from '../components/Grid'
import { ConditionDot, StatusBadge } from '../components/ui'
import type { Column } from '../lib/columns'
import { bytes, length, repoOf, shortImage, tagOf } from '../lib/format'
import { CONDITION_RANK, STATUS_LABELS } from '../lib/labels'
import { oneOf } from '../lib/oneOf'
import { navigate } from '../lib/router'
import { useNow } from '../lib/useNow'
import classes from './Containers.module.css'

type Show = 'all' | 'service' | 'oneshot' | 'problems'
const SHOWS: Show[] = ['all', 'service', 'oneshot', 'problems']

type Cell = ICellRendererParams<ContainerRow>

const GRADE_RANK: Partial<Record<string, number>> = { A: 5, B: 4, C: 3, D: 2, F: 1 }

const DIM = classes.dim ?? ''
const NOTICE = classes.notice ?? ''

function yesNo(value: boolean | null | undefined, yes: string, no: string): string {
  if (value === null || value === undefined) return ''
  return value ? yes : no
}

function columns(now: number): Column<ContainerRow>[] {
  return [
    {
      headerName: 'Name',
      colId: 'name',
      field: 'name',
      pin: true,
      width: 200,
      phone: { width: 150 },
      comparator: (a: string, b: string) => a.localeCompare(b),
      cellRenderer: ({ data }: Cell) =>
        data && (
          <span className={classes.name}>
            <ConditionDot condition={data.condition} />
            <span className={classes.nameText}>{data.name}</span>
          </span>
        ),
      getQuickFilterText: ({ data }) => `${data.name} ${data.project ?? ''} ${data.service ?? ''}`,
    },
    {
      headerName: 'Status',
      colId: 'status',
      valueGetter: ({ data }) => (data ? CONDITION_RANK[data.condition] : 0),
      width: 130,
      cellRenderer: ({ data }: Cell) =>
        data && <StatusBadge status={data.status} role={data.role} />,
      getQuickFilterText: ({ data }) => `${STATUS_LABELS[data.status]} ${data.condition}`,
    },
    {
      headerName: 'Problem',
      colId: 'problem',
      valueGetter: ({ data }) => data?.issues[0]?.title ?? '',
      width: 200,
      cellClass: DIM,
    },
    {
      headerName: 'For',
      colId: 'since',
      valueGetter: ({ data }) => (data ? now - data.statusSince : 0),
      valueFormatter: ({ value }: { value: number }) => length(value),
      fits: ['59m', '23h 59m', '30d 23h'],
    },
    {
      headerName: 'Restarts',
      colId: 'restarts',
      field: 'restarts',
      type: 'rightAligned',
      headerTooltip: 'Automatic restarts in the last 24 hours',
      fits: ['999'],
      cellClass: ({ value }: { value: number }) => (value > 0 ? classes.warn : classes.dim),
    },
    {
      headerName: 'Role',
      colId: 'role',
      valueGetter: ({ data }) => (data?.role === 'oneshot' ? 'One-shot' : 'Service'),
      fits: ['One-shot'],
      cellClass: DIM,
    },
    {
      headerName: 'Project',
      colId: 'project',
      valueGetter: ({ data }) => data?.project ?? '',
      width: 120,
      cellClass: DIM,
    },
    {
      headerName: 'Image',
      colId: 'image',
      valueGetter: ({ data }) => (data?.image ? shortImage(repoOf(data.image.reference)) : ''),
      width: 230,
      cellClass: 'mono',
    },
    {
      headerName: 'Tag',
      colId: 'tag',
      valueGetter: ({ data }) => (data?.image ? tagOf(data.image.reference) : ''),
      width: 110,
      cellClass: 'mono',
    },
    {
      headerName: 'Version',
      colId: 'version',
      valueGetter: ({ data }) => data?.image?.version ?? '',
      width: 110,
      cellClass: 'mono',
    },
    {
      headerName: 'Update',
      colId: 'update',
      valueGetter: ({ data }) =>
        data?.updateAvailable ? (data.updateAvailable.version ?? 'pulled') : '',
      headerTooltip: 'A newer image of its tag is on the host, not running yet',
      width: 100,
      cellClass: NOTICE,
    },
    {
      headerName: 'Grade',
      colId: 'grade',
      // By the grade, then the score: a failed check caps the grade, so a D may score more than a B.
      valueGetter: ({ data }) =>
        data?.grade == null ? -1 : (GRADE_RANK[data.grade] ?? 0) * 1000 + (data.score ?? 0),
      fits: ['Grade'],
      headerTooltip: 'How well it is configured: user, read-only, capabilities, limits, mounts, …',
      cellRenderer: ({ data }: Cell) =>
        data?.grade != null && (
          <span className={classes.grade} data-grade={data.grade}>
            {data.grade}
          </span>
        ),
    },
    {
      headerName: 'User',
      colId: 'user',
      valueGetter: ({ data }) => (data?.user == null ? '' : data.user === '' ? 'root' : data.user),
      width: 110,
      cellClass: 'mono',
    },
    {
      headerName: 'Read-only',
      colId: 'readOnly',
      valueGetter: ({ data }) => yesNo(data?.readOnly, 'yes', 'no'),
      fits: ['Read-only'],
    },
    {
      headerName: 'Memory',
      colId: 'memory',
      valueGetter: ({ data }) => data?.memory ?? 0,
      valueFormatter: ({ value }: { value: number }) => (value > 0 ? bytes(value) : 'unlimited'),
      type: 'rightAligned',
      fits: ['unlimited', '1023 MiB'],
    },
    {
      headerName: 'Health check',
      colId: 'healthcheck',
      valueGetter: ({ data }) => (data?.hasHealthcheck === true ? (data.health ?? 'yes') : 'none'),
      width: 110,
    },
    {
      headerName: 'Restart policy',
      colId: 'restartPolicy',
      valueGetter: ({ data }) => data?.restartPolicy ?? '',
      width: 130,
      cellClass: 'mono',
    },
    {
      headerName: 'Image size',
      colId: 'imageSize',
      valueGetter: ({ data }) => data?.imageSize ?? 0,
      valueFormatter: ({ value }: { value: number }) => (value > 0 ? bytes(value) : ''),
      type: 'rightAligned',
      fits: ['1023.9 MiB'],
    },
    {
      headerName: 'Mounts',
      colId: 'mounts',
      field: 'mounts',
      type: 'rightAligned',
      fits: ['Mounts'],
    },
  ]
}

export function ContainersScreen() {
  const containers = useContainers()
  const [search, setSearch] = useState('')
  const [show, setShow] = useState<Show>('all')
  const [archived, setArchived] = useState(false)
  // Durations in the grid: current to the minute.
  const now = useNow(60_000)
  const rows = (containers.data ?? []).filter((c) => {
    if (c.archived && !archived) return false
    switch (show) {
      case 'service':
      case 'oneshot':
        return c.role === show
      case 'problems':
        return c.condition !== 'ok'
      default:
        return true
    }
  })
  const sorted = rows.toSorted(
    (a, b) =>
      CONDITION_RANK[b.condition] - CONDITION_RANK[a.condition] || a.name.localeCompare(b.name),
  )
  const archivedCount = (containers.data ?? []).filter((c) => c.archived).length
  return (
    <div className={classes.screen}>
      <div className={classes.filters}>
        <div className={classes.searchRow}>
          <TextInput
            className={classes.search}
            placeholder="Search names, images, statuses"
            leftSection={<IconSearch size={16} />}
            value={search}
            onChange={(e) => {
              setSearch(e.currentTarget.value)
            }}
          />
          {archivedCount > 0 && (
            <Chip
              className={classes.archived}
              checked={archived}
              onChange={setArchived}
              variant="outline"
              title="Containers removed long ago"
            >
              Removed {archivedCount}
            </Chip>
          )}
        </div>
        <SegmentedControl
          className={classes.show}
          value={show}
          onChange={(v) => {
            if (oneOf(SHOWS, v)) setShow(v)
          }}
          data={[
            { value: 'all', label: 'All' },
            { value: 'service', label: 'Services' },
            { value: 'oneshot', label: 'One-shots' },
            { value: 'problems', label: 'Problems' },
          ]}
        />
      </div>
      <Grid
        rows={sorted}
        columns={columns(now)}
        filter={search}
        getRowId={(r) => String(r.id)}
        onRowClick={(r) => {
          navigate('container', { id: String(r.id) })
        }}
      />
    </div>
  )
}
