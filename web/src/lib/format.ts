/** "3m", "2h 5m", "4d 3h": a length of time, compactly (two units at most). */
export function length(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000))
  if (s < 60) return `${String(s)}s`
  const m = Math.floor(s / 60)
  if (m < 60) return `${String(m)}m`
  const h = Math.floor(m / 60)
  if (h < 24) return m % 60 === 0 ? `${String(h)}h` : `${String(h)}h ${String(m % 60)}m`
  const d = Math.floor(h / 24)
  return h % 24 === 0 ? `${String(d)}d` : `${String(d)}d ${String(h % 24)}h`
}

/** "5m ago". */
export function ago(ms: number, now: number): string {
  const diff = now - ms
  if (diff < 5_000) return 'just now'
  return `${length(diff)} ago`
}

// Times are on a 24-hour clock whatever the locale says (no AM/PM); the rest (the order, month names) is the locale's.
const H23 = { hourCycle: 'h23' } as const

const timeFormat = new Intl.DateTimeFormat(undefined, {
  ...H23,
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})
const dateTimeFormat = new Intl.DateTimeFormat(undefined, {
  ...H23,
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
})
const fullFormat = new Intl.DateTimeFormat(undefined, {
  ...H23,
  year: 'numeric',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})
const clockFormat = new Intl.DateTimeFormat(undefined, {
  ...H23,
  hour: '2-digit',
  minute: '2-digit',
})

/** Hours and minutes: `14:05`. */
export function clock(ms: number): string {
  return clockFormat.format(ms)
}

/** A date with hours and minutes: `30 Nov, 14:05`. */
export function dateTime(ms: number): string {
  return dateTimeFormat.format(ms)
}

/** A moment, as briefly as it is clear: the time today, else the date and time. */
export function when(ms: number, now: number): string {
  const today = new Date(now).toDateString() === new Date(ms).toDateString()
  return today ? timeFormat.format(ms) : dateTimeFormat.format(ms)
}

export function full(ms: number): string {
  return fullFormat.format(ms)
}

export function bytes(n: number): string {
  if (n <= 0) return '0'
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let value = n
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit += 1
  }
  const digits = value >= 100 || unit === 0 ? 0 : 1
  return `${value.toFixed(digits)} ${units[unit] ?? ''}`
}

/** An image reference without the registry's noise: `ghcr.io/a/b:1` stays, `docker.io/library/x` is `x`. */
export function shortImage(reference: string): string {
  return reference.replace(/^(docker\.io\/|index\.docker\.io\/)?(library\/)?/u, '')
}

/** The tag of an image reference, `latest` when there is none. */
export function tagOf(reference: string): string {
  const name = reference.split('@')[0] ?? reference
  const slash = name.lastIndexOf('/')
  const colon = name.lastIndexOf(':')
  return colon > slash ? name.slice(colon + 1) : 'latest'
}

export function shortId(id: string): string {
  return id.replace(/^sha256:/u, '').slice(0, 12)
}

/** The repository of an image reference: without its tag or digest (a registry's port stays). */
export function repoOf(reference: string): string {
  const name = reference.split('@')[0] ?? reference
  const slash = name.lastIndexOf('/')
  const colon = name.lastIndexOf(':')
  return colon > slash ? name.slice(0, colon) : name
}
