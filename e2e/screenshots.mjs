// Screenshots of the UI for the docs, from the demo in the e2e VM (KEEP_VM=1 e2e/run.sh demo first; mise run
// screenshots does both): every screen on a phone and a desktop, dark and light, into docs/screenshots/ as WebP. The
// browser is the system's Chromium, through playwright-core. Times are shown in UTC, as the demo's schedule is.
//
//   node e2e/screenshots.mjs [--scale 1|2] [--only phone|desktop] [--scheme dark|light] [--out <dir>]
//
// Forwards a port to the VM for as long as it runs. Logs what the pages print to the console, and fails on errors.
import { spawn } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { chromium } from 'playwright-core'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, arg, i, all) => (arg.startsWith('--') ? [...pairs, [arg.slice(2), all[i + 1]]] : pairs), []),
)
const scale = Number(args.scale ?? 2)
const out = args.out ?? join(root, 'docs', 'screenshots')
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

// Taller pages are cut at this height (CSS pixels).
const devices = {
  phone: { options: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true }, cut: 2400 },
  desktop: { options: { viewport: { width: 1440, height: 900 } }, cut: 1800 },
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
const id = (key) => {
  const found = containers.find((c) => c.key === key)?.id
  if (found === undefined) throw new Error(`no container ${key}: is the demo running?`)
  return found
}

// [name, hash, what to do before the screenshot, whole page]
const pages = [
  ['status', '#/status', (page) => page.getByText('7d', { exact: true }).first().click(), true],
  ['containers', '#/containers', null, false],
  ['container', `#/container?id=${id('compose:shop/api')}`, null, true],
  ['container-config', `#/container?id=${id('name:ci-runner')}&tab=config`, null, true],
  ['container-images', `#/container?id=${id('compose:shop/storefront')}&tab=images`, null, true],
  ['events', '#/events', null, true],
]

// A PNG as WebP, encoded by the browser.
const webp = async (page, png) =>
  Buffer.from(
    await page.evaluate(async (data) => {
      const img = new Image()
      img.src = `data:image/png;base64,${data}`
      await img.decode()
      const canvas = document.createElement('canvas')
      canvas.width = img.naturalWidth
      canvas.height = img.naturalHeight
      canvas.getContext('2d').drawImage(img, 0, 0)
      return canvas.toDataURL('image/webp', 0.85).split(',')[1]
    }, png.toString('base64')),
    'base64',
  )

const errors = []
const userDataDir = mkdtempSync(join(tmpdir(), 'contmon-shots-'))
try {
  for (const [device, { options, cut }] of Object.entries(devices)) {
    if (args.only && args.only !== device) continue
    for (const scheme of schemes) {
      const context = await chromium.launchPersistentContext(userDataDir, {
        executablePath: process.env.CHROMIUM ?? '/usr/bin/chromium',
        headless: true,
        args: ['--password-store=basic', '--use-mock-keychain', '--no-first-run', '--no-default-browser-check'],
        colorScheme: scheme,
        deviceScaleFactor: scale,
        locale: 'en-US',
        timezoneId: 'UTC',
        ...options,
      })
      const page = context.pages()[0] ?? (await context.newPage())
      const encoder = await context.newPage()
      page.on('console', (m) => {
        if (m.type() === 'error' || m.type() === 'warning') errors.push(`${device} ${scheme}: ${m.text()}`)
      })
      page.on('pageerror', (e) => errors.push(`${device} ${scheme}: ${e.message}`))
      // The scheme is the page's to choose: it follows the browser's on first load.
      await page.goto(base)
      await page.evaluate((s) => localStorage.setItem('mantine-color-scheme-value', s), scheme)
      for (const [name, hash, prepare, whole] of pages) {
        await page.goto(`${base}${hash}`)
        await page.reload()
        await page.waitForLoadState('networkidle')
        if (prepare) await prepare(page)
        await page.waitForTimeout(700)
        // A tall page through a viewport as tall as it (up to the cut), not a full-page capture: that one is taken
        // in slices, with the tab bar of a phone in each, and widgets measured for the smaller viewport.
        // It ends below the last text in it: a panel may be taller than what is in it. A grid counts as a whole (it
        // scrolls its rows itself, and has rows out of its view).
        if (whole) {
          const height = await page.evaluate(() => {
            const bottoms = [...document.querySelectorAll('body *')]
              .filter(
                (e) =>
                  e.classList.contains('ag-root-wrapper') ||
                  (e.children.length === 0 && e.textContent.trim() !== '' && e.closest('.ag-root-wrapper') === null),
              )
              .map((e) => e.getBoundingClientRect().bottom + window.scrollY)
            return Math.ceil(Math.max(...bottoms) + 32)
          })
          await page.setViewportSize({ width: options.viewport.width, height: Math.min(Math.max(height, options.viewport.height), cut) })
          await page.waitForTimeout(500)
        }
        const shot = await page.screenshot()
        await page.setViewportSize(options.viewport)
        writeFileSync(join(out, `${name}-${device}-${scheme}.webp`), await webp(encoder, shot))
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
