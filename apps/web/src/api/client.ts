import type {
  AuthSession,
  CaseVersion,
  CreateRunRequest,
  CustomField,
  DashboardStats,
  DefectUrlTemplate,
  Folder,
  Integration,
  LoginRequest,
  Milestone,
  Page,
  Project,
  Requirement,
  Role,
  RunCase,
  TestCase,
  TestPlan,
  TestRun,
  User,
} from './types'

const API_BASE = '/api/v1'

export class ApiError extends Error {
  status: number
  body: unknown

  constructor(status: number, message: string, body?: unknown) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.body = body
  }
}

type RequestOptions = Omit<RequestInit, 'body'> & {
  body?: unknown
  token?: string | null
}

async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const { body, token, headers, ...rest } = options
  const authToken = token ?? localStorage.getItem('suitrun.token')

  const res = await fetch(`${API_BASE}${path}`, {
    ...rest,
    headers: {
      Accept: 'application/json',
      ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}),
      ...(authToken ? { Authorization: `Bearer ${authToken}` } : {}),
      ...headers,
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  })

  if (!res.ok) {
    let errBody: unknown
    try {
      errBody = await res.json()
    } catch {
      errBody = await res.text()
    }
    throw new ApiError(res.status, `API ${res.status}: ${path}`, errBody)
  }

  if (res.status === 204) {
    return undefined as T
  }

  return (await res.json()) as T
}

export const api = {
  login: (payload: LoginRequest) =>
    request<AuthSession>('/auth/login', { method: 'POST', body: payload }),

  me: () => request<User>('/auth/me'),

  listProjects: () => request<Project[]>('/projects'),

  createProject: (body: { key: string; name: string; description?: string }) =>
    request<Project>('/projects', { method: 'POST', body }),

  getDashboard: (projectId: string) =>
    request<DashboardStats>(`/projects/${projectId}/reports/summary`),

  listFolders: (projectId: string) =>
    request<Folder[]>(`/projects/${projectId}/folders`),

  createFolder: (projectId: string, body: { name: string; parent_id?: string }) =>
    request<Folder>(`/projects/${projectId}/folders`, { method: 'POST', body }),

  listCases: (projectId: string, params?: { folderId?: string; q?: string }) => {
    const qs = new URLSearchParams()
    if (params?.folderId) qs.set('folder_id', params.folderId)
    if (params?.q) qs.set('q', params.q)
    const suffix = qs.toString() ? `?${qs}` : ''
    return request<Page<TestCase> | TestCase[]>(
      `/projects/${projectId}/cases${suffix}`,
    )
  },

  createCase: (
    projectId: string,
    body: { folder_id: string; title: string; summary?: string },
  ) =>
    request<TestCase>(`/projects/${projectId}/cases`, {
      method: 'POST',
      body,
    }),

  getCase: (_projectId: string, caseId: string) =>
    request<TestCase>(`/cases/${caseId}`),

  updateCase: (_projectId: string, caseId: string, body: Partial<TestCase>) =>
    request<TestCase>(`/cases/${caseId}`, {
      method: 'PUT',
      body,
    }),

  listCaseVersions: (_projectId: string, caseId: string) =>
    request<CaseVersion[]>(`/cases/${caseId}/versions`),

  listRuns: (projectId: string) =>
    request<TestRun[]>(`/projects/${projectId}/runs`),

  getRun: (_projectId: string, runId: string) =>
    request<TestRun>(`/runs/${runId}`),

  createRun: (projectId: string, body: CreateRunRequest) =>
    request<TestRun>(`/projects/${projectId}/runs`, { method: 'POST', body }),

  listRunCases: (_projectId: string, runId: string) =>
    request<RunCase[]>(`/runs/${runId}/tests`),

  postResult: (
    testId: string,
    body: { status: string; comment?: string; defects?: string[] },
  ) =>
    request<unknown>(`/tests/${testId}/results`, {
      method: 'POST',
      body,
    }),

  listPlans: (projectId: string) =>
    request<TestPlan[]>(`/projects/${projectId}/plans`),

  createPlan: (projectId: string, body: Partial<TestPlan>) =>
    request<TestPlan>(`/projects/${projectId}/plans`, { method: 'POST', body }),

  listMilestones: (projectId: string) =>
    request<Milestone[]>(`/projects/${projectId}/milestones`),

  createMilestone: (projectId: string, body: Partial<Milestone>) =>
    request<Milestone>(`/projects/${projectId}/milestones`, {
      method: 'POST',
      body,
    }),

  listRequirements: (projectId: string) =>
    request<Requirement[]>(`/projects/${projectId}/requirements`),

  createRequirement: (projectId: string, body: Partial<Requirement>) =>
    request<Requirement>(`/projects/${projectId}/requirements`, {
      method: 'POST',
      body,
    }),

  listUsers: () => request<User[]>('/admin/users'),

  listRoles: () =>
    request<Role[]>('/admin/users').then(() => [] as Role[]).catch(() => [] as Role[]),

  listCustomFields: (_projectId: string) =>
    Promise.resolve([] as CustomField[]),

  createCustomField: (_projectId: string, body: Partial<CustomField>) =>
    Promise.resolve(body as CustomField),

  listIntegrations: () =>
    request<{ configured: boolean }>('/integrations/oidc').then((oidc) => {
      const item: Integration = {
        id: 'oidc',
        name: 'OIDC',
        kind: 'oidc',
        type: 'oidc',
        config: {},
        enabled: Boolean(oidc.configured),
      }
      return [item]
    }),

  listDefectTemplates: () => Promise.resolve([] as DefectUrlTemplate[]),

  upsertDefectTemplate: (body: Partial<DefectUrlTemplate>) =>
    Promise.resolve(body as DefectUrlTemplate),

  search: (q: string) => request<unknown>(`/search?q=${encodeURIComponent(q)}`),

  draftCase: (title: string) =>
    request<{ title: string; summary: string; steps: unknown[] }>(
      '/ai/draft-case',
      { method: 'POST', body: { title } },
    ),
}
