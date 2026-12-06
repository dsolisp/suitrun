import createClient, { type Middleware } from 'openapi-fetch'
import type { components, paths } from './schema'

export type { components, paths }
export type Schemas = components['schemas']

export type SuitrunClientOptions = {
  /** Origin only (e.g. `https://api.example.com` or `''` for same-origin). Paths include `/api/v1/...`. */
  baseUrl?: string
  /** Called per request; omit or return null to skip Authorization. */
  getToken?: () => string | null | undefined
  fetch?: typeof fetch
}

export class SuitrunApiError extends Error {
  status: number
  body: unknown

  constructor(status: number, message: string, body?: unknown) {
    super(message)
    this.name = 'SuitrunApiError'
    this.status = status
    this.body = body
  }
}

type OpenapiResult<T> = {
  data?: T
  error?: unknown
  response: Response
}

/** Throw `SuitrunApiError` when openapi-fetch reports an error response. */
export async function unwrap<T>(result: Promise<OpenapiResult<T>>): Promise<T> {
  const { data, error, response } = await result
  if (!response.ok || error !== undefined) {
    throw new SuitrunApiError(
      response.status,
      `API ${response.status}: ${response.url}`,
      error ?? data,
    )
  }
  return data as T
}

/** Typed openapi-fetch client with optional Bearer middleware. */
export function createSuitrunClient(options: SuitrunClientOptions = {}) {
  const client = createClient<paths>({
    baseUrl: options.baseUrl ?? '',
    fetch: options.fetch,
  })

  if (options.getToken) {
    const getToken = options.getToken
    const auth: Middleware = {
      async onRequest({ request }) {
        const token = getToken()
        if (token) {
          request.headers.set('Authorization', `Bearer ${token}`)
        }
        return request
      },
    }
    client.use(auth)
  }

  return client
}

export type SuitrunClient = ReturnType<typeof createSuitrunClient>
