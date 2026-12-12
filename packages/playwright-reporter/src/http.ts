/** Minimal Suitrun HTTP helper — no runtime dependency on `@suitrun/api-client`. */

export class SuitrunHttpError extends Error {
  status: number
  headers: Headers
  body: unknown

  constructor(status: number, message: string, headers: Headers, body?: unknown) {
    super(message)
    this.name = 'SuitrunHttpError'
    this.status = status
    this.body = body
    this.headers = headers
  }
}

export type HttpClient = {
  postJson: <T>(
    path: string,
    body: unknown,
    headers?: Record<string, string>,
  ) => Promise<T>
  putJson: <T>(path: string, body: unknown) => Promise<T>
}

/** Cap for `Retry-After` / backoff waits (independent of per-request timeout). */
export const MAX_RETRY_DELAY_MS = 60_000

export function createHttpClient(opts: {
  baseUrl: string
  token: string
  fetch: typeof fetch
}): HttpClient {
  const base = opts.baseUrl.replace(/\/+$/, '')

  async function request<T>(
    method: string,
    path: string,
    body: unknown,
    extra?: Record<string, string>,
  ): Promise<T> {
    const res = await opts.fetch(`${base}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${opts.token}`,
        'content-type': 'application/json',
        ...extra,
      },
      body: JSON.stringify(body),
    })
    const text = await res.text()
    let parsed: unknown = undefined
    if (text) {
      try {
        parsed = JSON.parse(text)
      } catch {
        parsed = text
      }
    }
    if (!res.ok) {
      throw new SuitrunHttpError(
        res.status,
        `API ${res.status}: ${res.url}`,
        res.headers,
        parsed,
      )
    }
    // Empty / 204 bodies are valid success — do not coerce to a throw site.
    return (parsed === undefined ? ({} as T) : parsed) as T
  }

  return {
    postJson: (path, body, headers) => request('POST', path, body, headers),
    putJson: (path, body) => request('PUT', path, body),
  }
}

/**
 * Parse Retry-After (delta-seconds). Ignores HTTP-date form.
 * Caps to `capMs` (callers pass `MAX_RETRY_DELAY_MS`).
 */
export function retryAfterMs(
  headers: Headers,
  capMs: number = MAX_RETRY_DELAY_MS,
): number | undefined {
  const raw = headers.get('retry-after')
  if (!raw) return undefined
  const secs = Number(raw)
  if (!Number.isFinite(secs) || secs < 0) return undefined
  return Math.min(Math.trunc(secs * 1000), capMs)
}
