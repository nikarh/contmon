// The header's version: the release, or the commit of a build of main; it opens the full version.

import type { DockerInfo } from '../api/generated/model'
import { cx } from '../lib/cx'
import { shortVersion } from '../lib/version'
import { Info } from './Info'
import classes from './Shell.module.css'

export function Version({ version, docker }: { version: string; docker: DockerInfo }) {
  return (
    <Info
      label="Versions"
      width={300}
      className={cx(classes.version)}
      trigger={<span className={classes.versionText}>{shortVersion(version)}</span>}
    >
      <dl className={classes.versions}>
        <dt>Contmon</dt>
        <dd className="mono">{version}</dd>
        <dt>Docker</dt>
        <dd className="mono">{docker.connected ? docker.version : 'not reachable'}</dd>
      </dl>
    </Info>
  )
}
