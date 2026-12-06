import {
  createSuitrunClient,
  SuitrunApiError,
  unwrap,
  type Schemas,
} from '@suitrun/api-client'

/** Alias kept for existing UI imports; same class as `@suitrun/api-client`. */
export { SuitrunApiError as ApiError }

const client = createSuitrunClient({
  getToken: () =>
    typeof localStorage === 'undefined'
      ? null
      : localStorage.getItem('suitrun.token'),
})

/** Live API calls used by the SPA. Types come from the generated OpenAPI schema. */
export const api = {
  login: (body: Schemas['LoginRequest']) =>
    unwrap(client.POST('/api/v1/auth/login', { body })),

  me: () => unwrap(client.GET('/api/v1/auth/me')),

  createRun: (projectId: string, body: Schemas['CreateRun']) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/runs', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  updateCase: (caseId: string, body: Schemas['UpdateCase']) =>
    unwrap(
      client.PUT('/api/v1/cases/{id}', {
        params: { path: { id: caseId } },
        body,
      }),
    ),
}
