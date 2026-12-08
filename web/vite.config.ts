import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { brotliCompressSync, constants, gzipSync } from 'node:zlib'
import type { ClientRequest } from 'node:http'
import { defineConfig, type Plugin, type ProxyOptions } from 'vite'
import react from '@vitejs/plugin-react'

/** Writes a brotli (`.br`) and a gzip (`.gz`) copy next to each text file of the build, for the backend to send instead of the file to browsers that accept them. Only where it saves something worth a request. */
function precompress(): Plugin {
  const text = /\.(html|js|mjs|css|svg|json|webmanifest|txt)$/u
  let outDir = ''
  return {
    name: 'contmon-precompress',
    apply: 'build',
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir)
    },
    closeBundle() {
      const walk = (dir: string): string[] =>
        readdirSync(dir).flatMap((name) => {
          const path = join(dir, name)
          return statSync(path).isDirectory() ? walk(path) : [path]
        })
      for (const path of walk(outDir).filter((p) => text.test(p))) {
        const bytes = readFileSync(path)
        if (bytes.length < 256) continue
        const br = brotliCompressSync(bytes, {
          params: {
            [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY,
            [constants.BROTLI_PARAM_SIZE_HINT]: bytes.length,
          },
        })
        const gz = gzipSync(bytes, { level: 9 })
        if (br.length < bytes.length * 0.9) writeFileSync(`${path}.br`, br)
        if (gz.length < bytes.length * 0.9) writeFileSync(`${path}.gz`, gz)
      }
    },
  }
}

// The backend of `mise run dev` (scripts/dev.sh), unless told otherwise. `mise run dev:remote` sets CONTMON_UI to a
// Contmon running elsewhere (behind its proxy) instead, and CONTMON_UI_COOKIE to what that proxy wants to see for a
// signed-in browser (a session cookie, `name=value`), so that this UI is tried on real containers.
const remote = process.env.CONTMON_UI !== undefined
const backend = process.env.CONTMON_UI ?? process.env.CONTMON_BACKEND ?? 'http://127.0.0.1:8080'
const cookie = process.env.CONTMON_UI_COOKIE ?? ''

/** The proxy to a Contmon elsewhere: it is asked for by its own name, from its own origin (it only takes a WebSocket
 * from a page of its own), with the session cookie. */
const remoteProxy: ProxyOptions = {
  target: backend,
  ws: true,
  changeOrigin: true,
  configure: (proxy) => {
    const sign = (req: ClientRequest) => {
      req.setHeader('origin', new URL(backend).origin)
      if (cookie !== '') req.setHeader('cookie', cookie)
    }
    proxy.on('proxyReq', sign)
    proxy.on('proxyReqWs', sign)
  },
}

// https://vite.dev/config/
export default defineConfig({
  // Relative asset URLs, so the app also works under a path prefix behind a reverse proxy.
  base: './',
  plugins: [react(), precompress()],
  build: {
    // The oldest browsers supported: those with ES2023 (toSorted and the like, lib in tsconfig). Only syntax is
    // compiled down to them; built-in APIs aren't polyfilled.
    target: ['chrome110', 'edge110', 'firefox115', 'safari16'],
    outDir: 'dist',
    emptyOutDir: true,
    // Built into the binary: no source maps, and a warning only for really large chunks.
    sourcemap: false,
    chunkSizeWarningLimit: 2500,
  },
  server: {
    // The backend checks that a WebSocket's Origin matches its Host, so the Host isn't rewritten for a local one.
    proxy: { '/api': remote ? remoteProxy : { target: backend, ws: true } },
  },
})
