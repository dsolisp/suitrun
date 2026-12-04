export type Id = string

export type ExecutionStatus =
  | 'passed'
  | 'failed'
  | 'blocked'
  | 'retest'
  | 'untested'

export type Project = {
  id: Id
  key: string
  name: string
  description?: string
  createdAt: string
}

export type User = {
  id: Id
  email: string
  displayName: string
  avatarUrl?: string
  role?: string
  roleIds?: Id[]
  active?: boolean
}

export type Role = {
  id: Id
  name: string
  permissions: string[]
}

export type Folder = {
  id: Id
  projectId: Id
  parentId: Id | null
  name: string
  path: string
  caseCount: number
}

export type Attachment = {
  id: Id
  name: string
  mimeType: string
  sizeBytes: number
  url: string
  createdAt: string
}

export type TestStep = {
  id: Id
  index: number
  action: string
  expected: string
  actionAttachments: Attachment[]
  expectedAttachments: Attachment[]
}

export type CaseVersion = {
  id: Id
  version: number
  createdAt: string
  createdBy: string
  summary: string
}

export type TestCase = {
  id: Id
  projectId: Id
  folderId: Id
  key: string
  title: string
  precondition?: string
  priority: 'P0' | 'P1' | 'P2' | 'P3'
  status: 'draft' | 'ready' | 'deprecated'
  tags: string[]
  steps: TestStep[]
  attachments: Attachment[]
  versions: CaseVersion[]
  updatedAt: string
}

export type Milestone = {
  id: Id
  projectId: Id
  name: string
  description?: string
  dueDate?: string
  status: 'open' | 'closed'
  progressPct: number
}

export type Requirement = {
  id: Id
  projectId: Id
  key: string
  title: string
  description?: string
  status: 'draft' | 'approved' | 'obsolete'
  linkedCaseIds: Id[]
}

export type TestPlan = {
  id: Id
  projectId: Id
  name: string
  description?: string
  milestoneId?: Id
  caseIds: Id[]
  updatedAt: string
}

export type TestRun = {
  id: Id
  projectId: Id
  name: string
  planId?: Id
  milestoneId?: Id
  assigneeId?: Id
  status: 'draft' | 'in_progress' | 'completed'
  createdAt: string
  stats: Record<ExecutionStatus, number>
}

export type RunCase = {
  id: Id
  runId: Id
  caseId: Id
  caseKey: string
  title: string
  status: ExecutionStatus
  comment?: string
  assigneeId?: string
  evidence?: Attachment[]
}

export type CustomField = {
  id: Id
  projectId: Id
  name: string
  entity: 'case' | 'run' | 'requirement'
  type: 'text' | 'number' | 'select' | 'multiselect' | 'date' | 'checkbox'
  options?: string[]
  required: boolean
}

export type DefectUrlTemplate = {
  id: Id
  name: string
  template: string
  enabled: boolean
}

export type Integration = {
  id: Id
  type?: 'defect_tracker' | 'oidc' | 'saml' | 'webhook'
  kind?: string
  name: string
  config?: Record<string, string>
  enabled: boolean
}

export type DashboardStats = {
  totalCases: number
  openRuns: number
  openMilestones: number
  requirementsCoveragePct: number
  recentRuns: TestRun[]
  statusBreakdown: Record<ExecutionStatus, number>
}

export type Page<T> = {
  items: T[]
  total: number
  page: number
  pageSize: number
}

export type CreateRunRequest = {
  name: string
  planId?: Id
  milestoneId?: Id
  caseIds?: Id[]
  case_ids?: Id[]
  include_all?: boolean
  assigneeId?: Id
}

export type LoginRequest = {
  email: string
  password: string
}

export type AuthSession = {
  token: string
  csrf_token?: string
  user: User & {
    display_name?: string
    global_role?: string
    permissions?: string[]
  }
}
