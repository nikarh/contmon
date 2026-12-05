import { IconActivityHeartbeat, IconBox, IconTimeline } from '@tabler/icons-react'
import type { ReactNode } from 'react'

import { useConnection, useMeta } from '../api/hooks'
import { href, type Screen } from '../lib/router'
import { useTabBarAutoHide } from '../lib/useTabBarAutoHide'
import { ConnectionBanner } from './ConnectionBanner'
import classes from './Shell.module.css'
import { Version } from './Version'

interface Tab {
  screen: Screen
  label: string
  icon: typeof IconBox
}

const TABS: Tab[] = [
  { screen: 'status', label: 'Status', icon: IconActivityHeartbeat },
  { screen: 'containers', label: 'Containers', icon: IconBox },
  { screen: 'events', label: 'Events', icon: IconTimeline },
]

export function Logo() {
  return (
    <svg viewBox="0 0 32 32" width="18" height="18" aria-hidden="true">
      <path
        d="M3 17h6l3-7 4 14 4-11 2 4h7"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}

export function Shell({ screen, children }: { screen: Screen; children: ReactNode }) {
  const connection = useConnection()
  const meta = useMeta()
  const tabBarHidden = useTabBarAutoHide(screen)
  // The tab of a container's page is the list it came from.
  const current = screen === 'container' ? 'containers' : screen
  const offline = connection.state !== 'open' && connection.down
  const docker = meta.data?.docker
  let dot: 'open' | 'connecting' | 'closed' = 'open'
  let status = 'Live'
  if (offline) {
    dot = 'closed'
    status = 'Offline'
  } else if (connection.state !== 'open') {
    dot = 'connecting'
    status = 'Connecting…'
  } else if (docker?.connected === false) {
    dot = 'closed'
    status = 'No Docker'
  }
  const title =
    docker === undefined
      ? status
      : `${status} · Docker ${docker.version}${docker.error === null ? '' : `: ${docker.error}`}`
  return (
    <>
      <header className={classes.header}>
        <div className={classes.headerInner}>
          <a className={classes.brand} href={href('status')}>
            <span className={classes.brandMark}>
              <Logo />
            </span>
            Contmon
          </a>
          <nav className={classes.nav} aria-label="Main">
            {TABS.map(({ screen: s, label, icon: Icon }) => (
              <a
                key={s}
                className={classes.navLink}
                href={href(s)}
                aria-current={s === current ? 'page' : undefined}
              >
                <Icon size={16} stroke={1.8} />
                {label}
              </a>
            ))}
          </nav>
          <div className={classes.spacer} />
          {meta.data !== undefined && (
            <Version version={meta.data.version} docker={meta.data.docker} />
          )}
          {/* A dot, its colour the connection's state; it pulses each time the server pushes an update. The
              remount (key) restarts the pulse. */}
          <div className={classes.connection} role="status" title={title} aria-label={status}>
            <span
              key={connection.received}
              className={classes.dot}
              data-state={dot}
              data-pulse={connection.received > 0 || undefined}
            />
          </div>
        </div>
      </header>
      <main className={classes.main}>
        {offline && <ConnectionBanner connection={connection} />}
        {!offline && docker?.connected === false && (
          <div className={classes.dockerDown} role="alert">
            Contmon can&apos;t reach Docker{docker.error === null ? '' : `: ${docker.error}`}. What
            is shown is from before.
          </div>
        )}
        <div className={classes.content} data-stale={offline || undefined}>
          {children}
        </div>
      </main>
      <nav className={classes.tabbar} aria-label="Main" data-hidden={tabBarHidden}>
        {TABS.map(({ screen: s, label, icon: Icon }) => (
          <a
            key={s}
            className={classes.tab}
            href={href(s)}
            aria-current={s === current ? 'page' : undefined}
          >
            <Icon size={22} stroke={1.7} />
            {label}
          </a>
        ))}
      </nav>
    </>
  )
}
