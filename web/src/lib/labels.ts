import type { Class, Condition, Kind, Role, Severity, Status } from '../api/generated/model'

export const STATUS_LABELS: Record<Status, string> = {
  running: 'Running',
  starting: 'Starting',
  unhealthy: 'Unhealthy',
  restarting: 'Restarting',
  looping: 'Restart loop',
  stopped: 'Stopped',
  failed: 'Failed',
  completed: 'Completed',
  paused: 'Paused',
  created: 'Created',
  absent: 'Removed',
  unknown: 'Unknown',
}

/** The color of a status: as the timeline classes it. */
export function statusTone(status: Status, role: Role): Class {
  switch (status) {
    case 'running':
      return 'ok'
    case 'completed':
      return 'done'
    case 'starting':
    case 'restarting':
    case 'paused':
      return 'warn'
    case 'stopped':
      return role === 'oneshot' ? 'off' : 'warn'
    case 'unhealthy':
    case 'looping':
    case 'failed':
      return 'bad'
    case 'created':
    case 'absent':
      return 'off'
    case 'unknown':
      return 'unknown'
  }
}

export const CONDITION_LABELS: Record<Condition, string> = {
  ok: 'OK',
  notice: 'Notice',
  warning: 'Warning',
  critical: 'Critical',
}

export const CONDITION_RANK: Record<Condition, number> = {
  critical: 3,
  warning: 2,
  notice: 1,
  ok: 0,
}

export const SEVERITY_LABELS: Record<Severity, string> = {
  critical: 'Critical',
  warning: 'Warning',
  change: 'Change',
  good: 'Recovery',
  info: 'Info',
}

export const SEVERITIES: Severity[] = ['critical', 'warning', 'change', 'good', 'info']

export const KIND_LABELS: Record<Kind, string> = {
  created: 'Created',
  recreated: 'Recreated',
  imageUpdated: 'Image update',
  configChanged: 'Config change',
  started: 'Started',
  restarted: 'Restarted',
  exited: 'Exited',
  oom: 'Out of memory',
  health: 'Health',
  paused: 'Paused',
  unpaused: 'Unpaused',
  renamed: 'Renamed',
  removed: 'Removed',
  loopStarted: 'Loop started',
  loopEnded: 'Loop ended',
}

export const KINDS: Kind[] = [
  'loopStarted',
  'loopEnded',
  'exited',
  'restarted',
  'oom',
  'health',
  'imageUpdated',
  'configChanged',
  'recreated',
  'created',
  'started',
  'removed',
  'renamed',
  'paused',
  'unpaused',
]

export const CLASS_LABELS: Record<Class, string> = {
  bad: 'Failing',
  warn: 'Degraded',
  unknown: 'Not watched',
  ok: 'Running',
  done: 'Completed',
  off: 'Not running',
  none: 'Not yet seen',
}
