import type { Change, Event, ImageRef } from '../api/generated/model'

export function isImage(value: unknown): value is ImageRef {
  return typeof value === 'object' && value !== null && 'pin' in value && 'id' in value
}

export function isChanges(value: unknown): value is Change[] {
  return (
    Array.isArray(value) && value.every((c) => typeof c === 'object' && c !== null && 'path' in c)
  )
}

/** What an event says beyond its message: the images of an update, the changes of a configuration. */
export function hasDetails(event: Event): boolean {
  const d = event.data
  if (d === null) return false
  return isImage(d.old) || isChanges(d.changes) || typeof d.output === 'string'
}
