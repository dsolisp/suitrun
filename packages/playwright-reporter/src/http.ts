/** Minimal Suitrun HTTP helper — no runtime dependency on `@suitrun/api-client`. */

export class SuitrunHttpError extends Error {
  status: number
  headers: Headers
  body: unknown

  constructor(status: number, message: string, headers: Headers, body?: unknown) {
    super(message)
    this.name = 'SuitrunHttpError'
    this.status = status
    this.headers = headers
    this.body = body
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
    return parsed as T
  }

  return {
    postJson: (path, body, headers) => request('POST', path, body, headers),
    putJson: (path, body) => request('PUT', path, body),
  }
}

/** Parse Retry-After (delta-seconds). Ignores HTTP-date form. */
export function retryAfterMs(headers: Headers, capMs: number): number | undefined {
  const raw = headers.get('retry-after')
  if (!raw) return undefined
  const secs = Number(raw)
  if (!Number.isFinite(secs) || secs < 0) return undefined
  return Math.min(Math.trunc(secs * 1000), capMs)
}
