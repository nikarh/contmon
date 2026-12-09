import {
  useInfiniteQuery,
  type InfiniteData,
  type QueryClient,
  useMutation,
  useQuery,
  useQueryClient,
  queryOptions,
} from '@tanstack/react-query'
import { useEffect, useMemo, useSyncExternalStore } from 'react'

import type { Event, EventPage, Kind, Severity } from './generated/model'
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

/** The parameters of `events.list` for a filter. */
export function eventParams(filter: EventFilter) {
  return {
    ...(filter.container === undefined ? {} : { container: filter.container }),
    ...(filter.severities === undefined || filter.severities.length === 0
      ? {}
      : { severities: filter.severities }),
    ...(filter.kinds === undefined || filter.kinds.length === 0 ? {} : { kinds: filter.kinds }),
  }
}

/** The newest event of a filter's, current as events come: what changes when there is another one. */
export function useNewestEvent(filter: EventFilter) {
  return useQuery({
    queryKey: ['events', 'newest', filter],
    queryFn: () => rpc.call('events.list', { ...eventParams(filter), limit: 1 }),
    select: (page) => page.events[0] ?? null,
  })
}

/** The pages of events of a filter are kept under a key of their own, out of reach of invalidations: refetching
 * them all would take every page loaded again. Newer events are added to the first one instead (useEvents), and the
 * pages after it never change: each starts after the last event of the one before. */
const PAGES = 'eventPages'

/** Whether `a` comes before `b` in a list of events, newest first: by time, then by id. */
function newer(a: Event, b: Event): boolean {
  return a.ts > b.ts || (a.ts === b.ts && a.id > b.id)
}

/** Events, newest first, a page at a time; current as newer events come, which are added at the top. */
export function useEvents(filter: EventFilter) {
  const client = useQueryClient()
  // Kept as text: a filter's object may be another one each render.
  const key = JSON.stringify(eventParams(filter))
  const params = useMemo(() => JSON.parse(key) as ReturnType<typeof eventParams>, [key])
  const queryKey = useMemo(() => [PAGES, key], [key])
  const query = useInfiniteQuery({
    queryKey,
    queryFn: ({ pageParam }) =>
      rpc.call('events.list', {
        ...params,
        ...(pageParam === null ? {} : { cursor: pageParam }),
        limit: PAGE,
      }),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    staleTime: Infinity,
    refetchOnReconnect: false,
  })

  // A newer event than the top one: the first page again, and those of it newer than the top go on top. When all of
  // it is newer, there may be more between it and the top: the pages start over.
  const newest = useNewestEvent(filter).data
  useEffect(() => {
    if (newest == null) return undefined
    // Another newer event, or another filter, before this is done: it is left to the next run.
    let cancelled = false
    const stopped = () => cancelled
    const pages = () => client.getQueryData<InfiniteData<EventPage, string | null>>(queryKey)
    const update = async () => {
      // A page being fetched would put back the pages as they were when it started.
      await client
        .getQueryCache()
        .find({ queryKey, exact: true })
        ?.promise?.catch(() => undefined)
      const top = pages()?.pages[0]?.events[0]
      if (stopped() || pages() === undefined || (top !== undefined && !newer(newest, top))) return
      const first = await rpc.call('events.list', { ...params, limit: PAGE })
      const data = pages()
      const head = data?.pages[0]?.events[0]
      if (stopped() || data === undefined) return
      const added = head === undefined ? first.events : first.events.filter((e) => newer(e, head))
      if (added.length === 0) return
      if (
        head === undefined ||
        (added.length === first.events.length && first.nextCursor !== null)
      ) {
        await client.resetQueries({ queryKey, exact: true })
        return
      }
      const ids = new Set(added.map((e) => e.id))
      client.setQueryData<InfiniteData<EventPage, string | null>>(queryKey, (d) => {
        const [page, ...rest] = d?.pages ?? []
        if (d === undefined || page === undefined) return d
        return {
          ...d,
          pages: [
            { ...page, events: [...added, ...page.events.filter((e) => !ids.has(e.id))] },
            ...rest,
          ],
        }
      })
    }
    void update()
    return () => {
      cancelled = true
    }
  }, [client, queryKey, params, newest])
  return query
}

/** Invalidates every query but the pages of events (see PAGES). */
function invalidateAll(client: QueryClient) {
  return client.invalidateQueries({ predicate: (q) => q.queryKey[0] !== PAGES })
}

/** Keeps what's shown current: what changed, as Contmon pushes it, makes the queries of it stale. */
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
          // Everything may have changed (Contmon reconnected to Docker, or this page fell behind).
          void invalidateAll(client)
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
        void invalidateAll(client)
      },
    )
  }, [client])
}
