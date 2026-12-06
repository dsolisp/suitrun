import type { paths } from './schema'

export type { paths }
export type SuitrunPaths = paths

export type SuitrunClientOptions = {
  baseUrl: string
  token?: string | null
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

async function request<T>(
  options: SuitrunClientOptions,
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const fetchImpl = options.fetch ?? fetch
  const headers = new Headers(init.headers)
  headers.set('Accept', 'application/json')
  if (init.body !== undefined && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }
  if (options.token) {
    headers.set('Authorization', `Bearer ${options.token}`)
  }

  const res = await fetchImpl(`${options.baseUrl.replace(/\/$/, '')}${path}`, {
    ...init,
    headers,
  })

  if (!res.ok) {
    let body: unknown
    try {
      body = await res.json()
    } catch {
      body = await res.text()
    }
    throw new SuitrunApiError(res.status, `API ${res.status}: ${path}`, body)
  }

  if (res.status === 204) {
    return undefined as T
  }

  return (await res.json()) as T
}

/** Thin typed client for Suitrun HTTP API (OpenAPI-backed paths). */
export function createSuitrunClient(options: SuitrunClientOptions) {
  return {
    login: (body: { email: string; password: string }) =>
      request<{ token: string; user: unknown }>(options, '/api/v1/auth/login', {
        method: 'POST',
        body: JSON.stringify(body),
      }),

    me: () => request<unknown>(options, '/api/v1/auth/me'),

    createToken: (body: { name?: string; scopes?: string[] }) =>
      request<{ id: string; name: string; scopes: string[]; token: string }>(
        options,
        '/api/v1/auth/tokens',
        { method: 'POST', body: JSON.stringify(body) },
      ),

    listTokens: (query?: { limit?: number; offset?: number }) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/auth/tokens${suffix}`,
      )
    },

    revokeToken: (id: string) =>
      request<void>(options, `/api/v1/auth/tokens/${id}`, { method: 'DELETE' }),

    listProjects: (query?: { limit?: number; offset?: number }) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/projects${suffix}`,
      )
    },

    listCases: (
      projectId: string,
      query?: { limit?: number; offset?: number; folder_id?: string },
    ) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      if (query?.folder_id) qs.set('folder_id', query.folder_id)
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/projects/${projectId}/cases${suffix}`,
      )
    },

    listRuns: (
      projectId: string,
      query?: { limit?: number; offset?: number },
    ) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/projects/${projectId}/runs${suffix}`,
      )
    },

    createRun: (
      projectId: string,
      body: { name: string; case_ids?: string[]; include_all?: boolean },
    ) =>
      request<unknown>(options, `/api/v1/projects/${projectId}/runs`, {
        method: 'POST',
        body: JSON.stringify(body),
      }),

    createResult: (
      testId: string,
      body: {
        status: string
        comment?: string
        elapsed_ms?: number | null
        error_signature?: string | null
        env?: string | null
        commit_sha?: string | null
        branch?: string | null
        attempt?: number | null
        raw_failure?: {
          type?: string | null
          message?: string | null
          stack?: string | null
          stdout?: string | null
          stderr?: string | null
        } | null
      },
    ) =>
      request<unknown>(options, `/api/v1/tests/${testId}/results`, {
        method: 'POST',
        body: JSON.stringify(body),
      }),

    getResult: (resultId: string) =>
      request<unknown>(options, `/api/v1/results/${resultId}`),

    listResultArtifacts: (
      resultId: string,
      query?: { limit?: number; offset?: number },
    ) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/results/${resultId}/artifacts${suffix}`,
      )
    },

    bulkResults: (
      runId: string,
      body: {
        dry_run?: boolean
        match?: string
        results: Array<{
          case_external_key?: string
          case_title?: string
          test_id?: string
          status: string
          comment?: string
          elapsed_ms?: number
          error_signature?: string | null
          env?: string | null
          commit_sha?: string | null
          branch?: string | null
          attempt?: number | null
          raw_failure?: {
            type?: string | null
            message?: string | null
            stack?: string | null
            stdout?: string | null
            stderr?: string | null
          } | null
        }>
      },
      headers?: { idempotencyKey?: string },
    ) =>
      request<{
        created: number
        matched: number
        unmatched: unknown[]
        errors: unknown[]
        dry_run: boolean
        created_results: Array<{
          index: number
          result_id: string
          key: string
        }>
      }>(options, `/api/v1/runs/${runId}/results/bulk`, {
        method: 'POST',
        body: JSON.stringify(body),
        headers: headers?.idempotencyKey
          ? { 'Idempotency-Key': headers.idempotencyKey }
          : undefined,
      }),

    listRunClusters: (
      runId: string,
      query?: { limit?: number; offset?: number },
    ) => {
      const qs = new URLSearchParams()
      if (query?.limit != null) qs.set('limit', String(query.limit))
      if (query?.offset != null) qs.set('offset', String(query.offset))
      const suffix = qs.toString() ? `?${qs}` : ''
      return request<{ items: unknown[]; total: number; limit: number; offset: number }>(
        options,
        `/api/v1/runs/${runId}/clusters${suffix}`,
      )
    },

    getCluster: (clusterId: string) =>
      request<{ cluster: unknown; members: unknown[] }>(
        options,
        `/api/v1/clusters/${clusterId}`,
      ),
  }
}

export type SuitrunClient = ReturnType<typeof createSuitrunClient>
