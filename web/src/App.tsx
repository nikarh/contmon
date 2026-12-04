import { useEffect } from 'react'

import { useContainers, useLive } from './api/hooks'
import { Shell } from './components/Shell'
import { useRoute, type Screen } from './lib/router'
import { ContainerScreen } from './screens/Container'
import { ContainersScreen } from './screens/Containers'
import { EventsScreen } from './screens/Events'
import { StatusScreen } from './screens/Status'

const TITLES: Record<Screen, string> = {
  status: 'Status',
  containers: 'Containers',
  container: 'Container',
  events: 'Events',
}

export function App() {
  const route = useRoute()
  useLive()
  const containers = useContainers()
  const id = Number(route.params.get('id'))
  const name =
    route.screen === 'container' ? containers.data?.find((c) => c.id === id)?.name : undefined
  const problems = containers.data?.filter(
    (c) => !c.archived && (c.condition === 'critical' || c.condition === 'warning'),
  ).length

  // The tab says where it is and whether something is wrong.
  useEffect(() => {
    const where = name ?? TITLES[route.screen]
    const count = problems === undefined || problems === 0 ? '' : `(${String(problems)}) `
    document.title = `${count}${where} · Contmon`
  }, [route.screen, name, problems])

  return (
    <Shell screen={route.screen}>
      {route.screen === 'status' && <StatusScreen />}
      {route.screen === 'containers' && <ContainersScreen />}
      {route.screen === 'container' && (
        <ContainerScreen key={id} id={id} tab={route.params.get('tab')} />
      )}
      {route.screen === 'events' && <EventsScreen />}
    </Shell>
  )
}
