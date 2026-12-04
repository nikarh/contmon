import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
  queryOptions,
} from '@tanstack/react-query'
import { useEffect, useSyncExternalStore } from 'react'

import type { Kind, Severity } from './generated/model'
import type { Range } from './generated/rpc'
import { rpc, type Connection } from './rpc'

export function useConnection(): Connection {
  return useSyncExternalStore(rpc.subscribeState, rpc.getConnection)
}

const PAGE = 100

export const queries = {
  meta: queryOptions({
    queryKey: ['meta'],
    queryFn: () => rpc.call('meta.get'),
    refetchInterval: 60_000,
  }),
  containers: queryOptions({
    queryKey: ['containers'],
    queryFn: () => rpc.call('containers.list'),
    // Times since, and conditions that change with time (a loop healing): now and then even when nothing happens.
    refetchInterval: 30_000,
  }),
  container: (id: number) =>
    queryOptions({
      queryKey: ['container', id],
      queryFn: () => rpc.call('container.get', { id }),
      refetchInterval: 30_000,
    }),
  timeline: (range: Range) =>
    queryOptions({
      queryKey: ['timeline', range],
      queryFn: () => rpc.call('timeline.get', { range }),
      refetchInterval: 60_000,
    }),
}

export const useMeta = () => useQuery(queries.meta)
export const useContainers = () => useQuery(queries.containers)
export const useContainer = (id: number) => useQuery(queries.container(id))
export const useTimeline = (range: Range) => useQuery(queries.timeline(range))

/** Archives a tracked container without a container now: its removal was intended. */
export function useArchive(id: number) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: () => rpc.call('container.archive', { id }),
    onSuccess: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: ['containers'] }),
        client.invalidateQueries({ queryKey: ['container', id] }),
      ]),
  })
}

export interface EventFilter {
  container?: number
  severities?: Severity[]
  kinds?: Kind[]
}

/** Events, newest first, a page at a time. */
export function useEvents(filter: EventFilter) {
  return useInfiniteQuery({
    queryKey: ['events', filter],
    queryFn: ({ pageParam }) =>
      rpc.call('events.list', {
        ...(filter.container === undefined ? {} : { container: filter.container }),
        ...(filter.severities === undefined || filter.severities.length === 0
          ? {}
          : { severities: filter.severities }),
        ...(filter.kinds === undefined || filter.kinds.length === 0 ? {} : { kinds: filter.kinds }),
        ...(pageParam === null ? {} : { before: pageParam }),
        limit: PAGE,
      }),
    initialPageParam: null as number | null,
    getNextPageParam: (last) => (last.more ? (last.events.at(-1)?.id ?? null) : null),
  })
}

/** Keeps what's shown current: what changed, as contmon pushes it, makes the queries of it stale. */
export function useLive(): void {
  const client = useQueryClient()
  useEffect(() => {
    let timeline: number | null = null
    return rpc.subscribe(
      'live.subscribe',
      (event) => {
        void client.invalidateQueries({ queryKey: ['containers'] })
        if (event.events.length > 0) void client.invalidateQueries({ queryKey: ['events'] })
        if (event.containers.length === 0 && event.events.length === 0) {
          // Everything may have changed (contmon reconnected to Docker, or this page fell behind).
          void client.invalidateQueries()
          return
        }
        for (const id of event.containers) {
          void client.invalidateQueries({ queryKey: ['container', id] })
        }
        // The timeline changes slowly: at most every few seconds.
        timeline ??= window.setTimeout(() => {
          timeline = null
          void client.invalidateQueries({ queryKey: ['timeline'] })
        }, 5_000)
      },
      () => undefined,
      // Subscribed (again, after a reconnect): what was missed meanwhile.
      () => {
        void client.invalidateQueries()
      },
    )
  }, [client])
}
