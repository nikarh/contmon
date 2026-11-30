// Screenshots of the UI, from the e2e VM's contmon (KEEP_VM=1 e2e/run.sh first): every screen on a phone and a
// desktop, dark and light, into out/screenshots/. The browser is the system's Chromium, through playwright-core.
//
//   node e2e/screenshots.mjs [--scale 1|2] [--only phone|desktop] [--scheme dark|light]
//
// Forwards a port to the VM for as long as it runs. Logs what the pages print to the console, and fails on errors.
import { spawn } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { chromium } from 'playwright-core'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, arg, i, all) => (arg.startsWith('--') ? [...pairs, [arg.slice(2), all[i + 1]]] : pairs), []),
)
const scale = Number(args.scale ?? 2)
const out = join(root, 'out', 'screenshots')
mkdirSync(out, { recursive: true })

const PORT = 18080
const forward = spawn(join(root, 'e2e', 'vm.sh'), ['forward', String(PORT), '8080'], { stdio: 'inherit' })
const base = `http://127.0.0.1:${PORT}/`
for (let i = 0; ; i += 1) {
  try {
    const r = await fetch(`${base}api/health`)
    if (r.ok) break
  } catch {
    // Not forwarded yet.
  }
  if (i > 100) throw new Error('the VM does not answer')
  await new Promise((r) => setTimeout(r, 100))
}

const devices = {
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
  desktop: { viewport: { width: 1440, height: 900 } },
}
const schemes = args.scheme ? [args.scheme] : ['dark', 'light']

// The tracked containers, to know which page is which.
const rpc = async (method, params) => {
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/api/ws`)
  await new Promise((r, e) => {
    ws.onopen = r
    ws.onerror = e
  })
  const result = await new Promise((r) => {
    ws.onmessage = (m) => r(JSON.parse(m.data).result)
    ws.send(JSON.stringify({ id: '1', method, ...(params ? { params } : {}) }))
  })
  ws.close()
  return result
}
const containers = await rpc('containers.list')
const id = (name) => containers.find((c) => c.name === name)?.id

const pages = [
  ['status', '#/status'],
  ['containers', '#/containers'],
  ['container-web', `#/container?id=${id('web')}`],
  ['container-crasher', `#/container?id=${id('crasher')}`],
  ['container-config', `#/container?id=${id('flaky')}&tab=config`],
  ['container-images', `#/container?id=${id('updated')}&tab=images`],
  ['events', '#/events'],
]

const errors = []
const userDataDir = mkdtempSync(join(tmpdir(), 'contmon-shots-'))
try {
  for (const [device, options] of Object.entries(devices)) {
    if (args.only && args.only !== device) continue
    for (const scheme of schemes) {
      const context = await chromium.launchPersistentContext(userDataDir, {
        executablePath: process.env.CHROMIUM ?? '/usr/bin/chromium',
        headless: true,
        args: ['--password-store=basic', '--use-mock-keychain', '--no-first-run', '--no-default-browser-check'],
        colorScheme: scheme,
        deviceScaleFactor: scale,
        ...options,
      })
      const page = context.pages()[0] ?? (await context.newPage())
      page.on('console', (m) => {
        if (m.type() === 'error' || m.type() === 'warning') errors.push(`${device} ${scheme}: ${m.text()}`)
      })
      page.on('pageerror', (e) => errors.push(`${device} ${scheme}: ${e.message}`))
      // The scheme is the page's to choose: it follows the browser's on first load.
      await page.goto(base)
      await page.evaluate((s) => localStorage.setItem('mantine-color-scheme-value', s), scheme)
      for (const [name, hash] of pages) {
        await page.goto(`${base}${hash}`)
        await page.reload()
        await page.waitForLoadState('networkidle')
        await page.waitForTimeout(700)
        const full = name !== 'containers'
        await page.screenshot({ path: join(out, `${name}-${device}-${scheme}.png`), fullPage: full })
      }
      await context.close()
    }
  }
} finally {
  rmSync(userDataDir, { recursive: true, force: true })
  forward.kill()
}
for (const e of errors) console.error(e)
console.log(`screenshots in ${out}`)
process.exit(errors.length > 0 ? 1 : 0)
