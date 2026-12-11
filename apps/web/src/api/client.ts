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

type PageQuery = { limit?: number; offset?: number }

/** Live API calls used by the SPA. Types come from the generated OpenAPI schema. */
export const api = {
  login: (body: Schemas['LoginRequest']) =>
    unwrap(client.POST('/api/v1/auth/login', { body })),

  me: () => unwrap(client.GET('/api/v1/auth/me')),

  listProjects: (query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects', {
        params: { query },
      }),
    ),

  updateProject: (id: string, body: Schemas['UpdateProject']) =>
    unwrap(
      client.PUT('/api/v1/projects/{id}', {
        params: { path: { id } },
        body,
      }),
    ),

  listFolders: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/folders', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  listCases: (
    projectId: string,
    query?: PageQuery & { folder_id?: string },
  ) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/cases', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  getCase: (id: string) =>
    unwrap(
      client.GET('/api/v1/cases/{id}', {
        params: { path: { id } },
      }),
    ),

  getCaseHistory: (id: string, query?: { limit?: number }) =>
    unwrap(
      client.GET('/api/v1/cases/{id}/history', {
        params: { path: { id }, query },
      }),
    ),

  updateCase: (caseId: string, body: Schemas['UpdateCase']) =>
    unwrap(
      client.PUT('/api/v1/cases/{id}', {
        params: { path: { id: caseId } },
        body,
      }),
    ),

  createCaseVersion: (caseId: string, body: Schemas['CreateCaseVersion']) =>
    unwrap(
      client.POST('/api/v1/cases/{id}/versions', {
        params: { path: { id: caseId } },
        body,
      }),
    ),

  listCaseVersions: (caseId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/cases/{id}/versions', {
        params: { path: { id: caseId }, query },
      }),
    ),

  listRuns: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/runs', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  getRun: (id: string) =>
    unwrap(
      client.GET('/api/v1/runs/{id}', {
        params: { path: { id } },
      }),
    ),

  createRun: (projectId: string, body: Schemas['CreateRun']) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/runs', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  listRunTests: (runId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/runs/{id}/tests', {
        params: { path: { id: runId }, query },
      }),
    ),

  createResult: (testId: string, body: Schemas['CreateResult']) =>
    unwrap(
      client.POST('/api/v1/tests/{id}/results', {
        params: { path: { id: testId } },
        body,
      }),
    ),

  runReportSummary: (runId: string) =>
    unwrap(
      client.GET('/api/v1/runs/{id}/reports/summary', {
        params: { path: { id: runId } },
      }),
    ),

  compareRuns: (runId: string, base: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/runs/{id}/compare', {
        params: {
          path: { id: runId },
          query: { base, ...query },
        },
      }),
    ),

  listRunClusters: (runId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/runs/{id}/clusters', {
        params: { path: { id: runId }, query },
      }),
    ),

  getCluster: (id: string) =>
    unwrap(
      client.GET('/api/v1/clusters/{id}', {
        params: { path: { id } },
      }),
    ),

  listSimilarClusters: (id: string, limit = 5) =>
    unwrap(
      client.GET('/api/v1/clusters/{id}/similar', {
        params: { path: { id }, query: { limit } },
      }),
    ),

  overrideClusterLabel: (
    id: string,
    body: Schemas['OverrideClusterLabel'],
  ) =>
    unwrap(
      client.POST('/api/v1/clusters/{id}/override', {
        params: { path: { id } },
        body,
      }),
    ),

  createClusterDefect: (id: string, body: Schemas['CreateClusterDefect']) =>
    unwrap(
      client.POST('/api/v1/clusters/{id}/defects', {
        params: { path: { id } },
        body,
      }),
    ),

  createClusterGithubIssue: (id: string) =>
    unwrap(
      client.POST('/api/v1/clusters/{id}/defects/github', {
        params: { path: { id } },
      }),
    ),

  listWebhooks: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/webhooks', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  createWebhook: (projectId: string, body: Schemas['CreateWebhook']) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/webhooks', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  suggestClusterQuarantine: (
    id: string,
    body: Schemas['CreateClusterQuarantine'],
  ) =>
    unwrap(
      client.POST('/api/v1/clusters/{id}/quarantine', {
        params: { path: { id } },
        body,
      }),
    ),

  downloadResultArtifact: (resultId: string, artifactId: string) =>
    unwrap(
      client.GET('/api/v1/results/{id}/artifacts/{artifact_id}', {
        params: {
          path: { id: resultId, artifact_id: artifactId },
        },
        parseAs: 'blob',
      }),
    ),

  overrideVisual: (id: string, body: Schemas['OverrideVisual']) =>
    unwrap(
      client.POST('/api/v1/results/{id}/visual/override', {
        params: { path: { id } },
        body,
      }),
    ),

  projectReportSummary: (projectId: string) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/reports/summary', {
        params: { path: { project_id: projectId } },
      }),
    ),

  listPlans: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/plans', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  getPlan: (id: string) =>
    unwrap(
      client.GET('/api/v1/plans/{id}', {
        params: { path: { id } },
      }),
    ),

  createPlan: (projectId: string, body: Schemas['CreatePlan']) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/plans', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  listMilestones: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/milestones', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  getMilestone: (id: string) =>
    unwrap(
      client.GET('/api/v1/milestones/{id}', {
        params: { path: { id } },
      }),
    ),

  createMilestone: (projectId: string, body: Schemas['CreateMilestone']) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/milestones', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  listRequirements: (projectId: string, query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/projects/{project_id}/requirements', {
        params: { path: { project_id: projectId }, query },
      }),
    ),

  getRequirement: (id: string) =>
    unwrap(
      client.GET('/api/v1/requirements/{id}', {
        params: { path: { id } },
      }),
    ),

  createRequirement: (
    projectId: string,
    body: Schemas['CreateRequirement'],
  ) =>
    unwrap(
      client.POST('/api/v1/projects/{project_id}/requirements', {
        params: { path: { project_id: projectId } },
        body,
      }),
    ),

  linkRequirementCases: (id: string, body: Schemas['LinkCases']) =>
    unwrap(
      client.POST('/api/v1/requirements/{id}/cases', {
        params: { path: { id } },
        body,
      }),
    ),

  listUsers: (query?: PageQuery) =>
    unwrap(
      client.GET('/api/v1/admin/users', {
        params: { query },
      }),
    ),

  patchUser: (id: string, body: Schemas['PatchUser']) =>
    unwrap(
      client.PATCH('/api/v1/admin/users/{id}', {
        params: { path: { id } },
        body,
      }),
    ),

  oidcStatus: () =>
    unwrap(client.GET('/api/v1/integrations/oidc')),

  githubStatus: () =>
    unwrap(client.GET('/api/v1/integrations/github')),
}
