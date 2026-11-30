// Why the WebSocket fails. A browser doesn't tell a page why a WebSocket handshake failed, so after one does the UI
// asks over plain HTTP: contmon answers `api/health` itself.

export type Problem =
  /** Plain HTTP reaches contmon, yet the WebSocket fails. */
  | { kind: 'answers' }
  /** Something in front of contmon answered with an error status. */
  | { kind: 'gateway'; status: number }
  /** The authenticating proxy in front wants a sign-in: it redirected, or answered 401. */
  | { kind: 'signin' }
  /** Something answered that isn't contmon. */
  | { kind: 'foreign' }
  /** Nothing answers at all. */
  | { kind: 'server' }

const TIMEOUT_MS = 5_000

function isHealth(value: unknown): boolean {
  return typeof value === 'object' && value !== null && 'contmon' in value
}

export async function diagnose(base: string): Promise<Problem> {
  let response: Response
  try {
    response = await fetch(`${base}api/health`, {
      cache: 'no-store',
      // A redirect is a sign-in page elsewhere: followed, it would fail as a cross-origin request.
      redirect: 'manual',
      signal: AbortSignal.timeout(TIMEOUT_MS),
    })
  } catch {
    return { kind: 'server' }
  }
  if (response.type === 'opaqueredirect' || response.status === 401) return { kind: 'signin' }
  if (!response.ok) return { kind: 'gateway', status: response.status }
  const body: unknown = await response.json().catch(() => null)
  return isHealth(body) ? { kind: 'answers' } : { kind: 'foreign' }
}
