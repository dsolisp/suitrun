import type {
  CustomField,
  DashboardStats,
  DefectUrlTemplate,
  Folder,
  Integration,
  Milestone,
  Project,
  Requirement,
  Role,
  RunCase,
  TestCase,
  TestPlan,
  TestRun,
  User,
} from './types'

export const MOCK_USER: User = {
  id: 'u-1',
  email: 'daniel@suitrun.dev',
  displayName: 'Daniel Solis',
  roleIds: ['role-admin'],
  active: true,
}

export const MOCK_PROJECTS: Project[] = [
  {
    id: 'p-1',
    key: 'SR',
    name: 'Suitrun Core',
    description: 'Primary TMS product project',
    createdAt: '2026-01-10T10:00:00Z',
  },
  {
    id: 'p-2',
    key: 'API',
    name: 'Platform API',
    description: 'Backend services and contracts',
    createdAt: '2026-02-01T10:00:00Z',
  },
]

export const MOCK_FOLDERS: Folder[] = [
  {
    id: 'f-root',
    projectId: 'p-1',
    parentId: null,
    name: 'All cases',
    path: '/',
    caseCount: 48,
  },
  {
    id: 'f-auth',
    projectId: 'p-1',
    parentId: 'f-root',
    name: 'Authentication',
    path: '/Authentication',
    caseCount: 12,
  },
  {
    id: 'f-runs',
    projectId: 'p-1',
    parentId: 'f-root',
    name: 'Test runs',
    path: '/Test runs',
    caseCount: 18,
  },
  {
    id: 'f-reports',
    projectId: 'p-1',
    parentId: 'f-root',
    name: 'Reports',
    path: '/Reports',
    caseCount: 8,
  },
  {
    id: 'f-sso',
    projectId: 'p-1',
    parentId: 'f-auth',
    name: 'SSO',
    path: '/Authentication/SSO',
    caseCount: 5,
  },
]

function mockScreenshotUrl(caseIndex: number, variant: number): string {
  const title = `Scenario ${caseIndex} · shot ${variant}`
  const accent = variant % 2 === 0 ? '#14b8a6' : '#38bdf8'
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="540" viewBox="0 0 960 540">
  <rect width="960" height="540" fill="#0f1419"/>
  <rect x="24" y="24" width="912" height="48" rx="8" fill="#1a222c"/>
  <circle cx="52" cy="48" r="8" fill="${accent}"/>
  <text x="72" y="54" fill="#e8eef4" font-family="ui-sans-serif,system-ui" font-size="16">${title}</text>
  <rect x="24" y="96" width="220" height="420" rx="8" fill="#1a222c"/>
  <rect x="44" y="120" width="180" height="14" rx="4" fill="#2a3440"/>
  <rect x="44" y="148" width="140" height="14" rx="4" fill="#2a3440"/>
  <rect x="44" y="176" width="160" height="14" rx="4" fill="${accent}" opacity="0.35"/>
  <rect x="260" y="96" width="676" height="420" rx="8" fill="#1a222c"/>
  <rect x="284" y="128" width="280" height="20" rx="4" fill="#e8eef4" opacity="0.85"/>
  <rect x="284" y="168" width="420" height="12" rx="3" fill="#8b9aab"/>
  <rect x="284" y="220" width="628" height="120" rx="8" fill="#0f1419" stroke="#2a3440"/>
  <rect x="308" y="248" width="200" height="12" rx="3" fill="#8b9aab"/>
  <rect x="308" y="276" width="360" height="12" rx="3" fill="#2a3440"/>
  <rect x="284" y="372" width="120" height="36" rx="8" fill="${accent}"/>
  <text x="312" y="395" fill="#ffffff" font-family="ui-sans-serif,system-ui" font-size="14">Continue</text>
</svg>`
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`
}

function makeCase(i: number, folderId: string): TestCase {
  return {
    id: `c-${i}`,
    projectId: 'p-1',
    folderId,
    key: `SR-${1000 + i}`,
    title: `Verify behavior for scenario ${i}`,
    precondition: 'User is authenticated and project is selected.',
    priority: (['P0', 'P1', 'P2', 'P3'] as const)[i % 4],
    status: i % 11 === 0 ? 'draft' : 'ready',
    tags: i % 2 === 0 ? ['smoke', 'regression'] : ['regression'],
    steps: [
      {
        id: `s-${i}-1`,
        index: 1,
        action: 'Open the target screen',
        expected: 'Screen loads without errors',
        actionAttachments: [
          {
            id: `a-${i}-action-1`,
            name: `step1-action-${i}.png`,
            mimeType: 'image/png',
            sizeBytes: 128000 + i * 100,
            url: mockScreenshotUrl(i, 1),
            createdAt: '2026-03-01T12:00:00Z',
          },
        ],
        expectedAttachments: [],
      },
      {
        id: `s-${i}-2`,
        index: 2,
        action: 'Perform the primary action',
        expected: 'Result matches expected outcome',
        actionAttachments: [],
        expectedAttachments: [
          {
            id: `a-${i}-expected-2`,
            name: `step2-expected-${i}.png`,
            mimeType: 'image/png',
            sizeBytes: 98000 + i * 80,
            url: mockScreenshotUrl(i, 2),
            createdAt: '2026-03-01T12:05:00Z',
          },
        ],
      },
      {
        id: `s-${i}-3`,
        index: 3,
        action: 'Validate audit trail',
        expected: 'Event is recorded with correct actor',
        actionAttachments: [],
        expectedAttachments: [],
      },
    ],
    attachments: [
      {
        id: `a-${i}-doc`,
        name: `spec-notes-${i}.pdf`,
        mimeType: 'application/pdf',
        sizeBytes: 42000 + i * 50,
        url: '#',
        createdAt: '2026-03-01T11:00:00Z',
      },
    ],
    versions: [
      {
        id: `v-${i}-2`,
        version: 2,
        createdAt: '2026-03-10T09:00:00Z',
        createdBy: 'Daniel Solis',
        summary: 'Clarified expected results',
      },
      {
        id: `v-${i}-1`,
        version: 1,
        createdAt: '2026-02-20T09:00:00Z',
        createdBy: 'Daniel Solis',
        summary: 'Initial version',
      },
    ],
    updatedAt: '2026-03-12T15:30:00Z',
  }
}

export const MOCK_CASES: TestCase[] = Array.from({ length: 80 }, (_, i) =>
  makeCase(
    i + 1,
    i % 5 === 0 ? 'f-sso' : i % 3 === 0 ? 'f-runs' : i % 2 === 0 ? 'f-auth' : 'f-reports',
  ),
)

export const MOCK_RUNS: TestRun[] = [
  {
    id: 'run-1',
    projectId: 'p-1',
    name: 'Sprint 24 regression',
    planId: 'plan-1',
    milestoneId: 'ms-1',
    assigneeId: 'u-1',
    status: 'in_progress',
    createdAt: '2026-03-14T08:00:00Z',
    stats: {
      passed: 42,
      failed: 3,
      blocked: 1,
      retest: 2,
      untested: 12,
    },
  },
  {
    id: 'run-2',
    projectId: 'p-1',
    name: 'SSO smoke',
    status: 'completed',
    createdAt: '2026-03-10T08:00:00Z',
    stats: {
      passed: 18,
      failed: 0,
      blocked: 0,
      retest: 0,
      untested: 0,
    },
  },
]

export const MOCK_RUN_CASES: RunCase[] = MOCK_CASES.slice(0, 24).map((c, i) => ({
  id: `rc-${i + 1}`,
  runId: 'run-1',
  caseId: c.id,
  caseKey: c.key,
  title: c.title,
  status:
    i < 10
      ? 'passed'
      : i < 12
        ? 'failed'
        : i < 13
          ? 'blocked'
          : i < 15
            ? 'retest'
            : 'untested',
  comment: i === 11 ? 'Intermittent timeout on step 2' : undefined,
  assigneeId: 'u-1',
}))

export const MOCK_PLANS: TestPlan[] = [
  {
    id: 'plan-1',
    projectId: 'p-1',
    name: 'Release regression pack',
    description: 'Core paths before each release',
    milestoneId: 'ms-1',
    caseIds: MOCK_CASES.slice(0, 40).map((c) => c.id),
    updatedAt: '2026-03-11T10:00:00Z',
  },
  {
    id: 'plan-2',
    projectId: 'p-1',
    name: 'Auth smoke pack',
    caseIds: MOCK_CASES.filter((c) => c.folderId === 'f-auth').map((c) => c.id),
    updatedAt: '2026-03-08T10:00:00Z',
  },
]

export const MOCK_MILESTONES: Milestone[] = [
  {
    id: 'ms-1',
    projectId: 'p-1',
    name: 'v1.0 GA',
    description: 'General availability',
    dueDate: '2026-04-15',
    status: 'open',
    progressPct: 68,
  },
  {
    id: 'ms-2',
    projectId: 'p-1',
    name: 'Beta exit',
    dueDate: '2026-02-28',
    status: 'closed',
    progressPct: 100,
  },
]

export const MOCK_REQUIREMENTS: Requirement[] = [
  {
    id: 'req-1',
    projectId: 'p-1',
    key: 'REQ-12',
    title: 'Passwordless login via OIDC',
    status: 'approved',
    linkedCaseIds: ['c-1', 'c-2', 'c-5'],
  },
  {
    id: 'req-2',
    projectId: 'p-1',
    key: 'REQ-18',
    title: 'Keyboard-first execution mode',
    status: 'approved',
    linkedCaseIds: ['c-20', 'c-21'],
  },
  {
    id: 'req-3',
    projectId: 'p-1',
    key: 'REQ-22',
    title: 'Custom fields on cases',
    status: 'draft',
    linkedCaseIds: [],
  },
]

export const MOCK_ROLES: Role[] = [
  {
    id: 'role-admin',
    name: 'Admin',
    permissions: ['*'],
  },
  {
    id: 'role-lead',
    name: 'QA Lead',
    permissions: ['cases:*', 'runs:*', 'plans:*', 'reports:read'],
  },
  {
    id: 'role-tester',
    name: 'Tester',
    permissions: ['cases:read', 'runs:execute', 'reports:read'],
  },
]

export const MOCK_USERS: User[] = [
  MOCK_USER,
  {
    id: 'u-2',
    email: 'maya@suitrun.dev',
    displayName: 'Maya Chen',
    roleIds: ['role-lead'],
    active: true,
  },
  {
    id: 'u-3',
    email: 'leo@suitrun.dev',
    displayName: 'Leo Park',
    roleIds: ['role-tester'],
    active: true,
  },
]

export const MOCK_CUSTOM_FIELDS: CustomField[] = [
  {
    id: 'cf-1',
    projectId: 'p-1',
    name: 'Component',
    entity: 'case',
    type: 'select',
    options: ['Auth', 'Runs', 'Reports', 'Admin'],
    required: true,
  },
  {
    id: 'cf-2',
    projectId: 'p-1',
    name: 'Automation ID',
    entity: 'case',
    type: 'text',
    required: false,
  },
]

export const MOCK_DEFECT_TEMPLATES: DefectUrlTemplate[] = [
  {
    id: 'dt-1',
    name: 'GitHub Issues',
    template:
      'https://github.com/org/repo/issues/new?title={{title}}&body={{steps}}',
    enabled: true,
  },
  {
    id: 'dt-2',
    name: 'Jira',
    template:
      'https://jira.example.com/secure/CreateIssueDetails!init.jspa?pid=10000&summary={{title}}',
    enabled: false,
  },
]

export const MOCK_INTEGRATIONS: Integration[] = [
  {
    id: 'int-1',
    type: 'oidc',
    name: 'Company OIDC',
    config: { issuer: 'https://auth.example.com' },
    enabled: true,
  },
  {
    id: 'int-2',
    type: 'saml',
    name: 'Enterprise SAML',
    config: { metadataUrl: 'https://idp.example.com/metadata' },
    enabled: false,
  },
]

export const MOCK_DASHBOARD: DashboardStats = {
  totalCases: MOCK_CASES.length,
  openRuns: 1,
  openMilestones: 1,
  requirementsCoveragePct: 74,
  recentRuns: MOCK_RUNS,
  statusBreakdown: {
    passed: 42,
    failed: 3,
    blocked: 1,
    retest: 2,
    untested: 12,
  },
}
