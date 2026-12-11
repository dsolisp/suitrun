import { lazy, Suspense } from 'react'
import {
  Outlet,
  createRootRoute,
  createRoute,
  createRouter,
  redirect,
} from '@tanstack/react-router'
import { RouteFallback } from '@/components/layout/RouteFallback'
import { LoginPage } from '@/pages/LoginPage'
import type { ExecutionStatus } from '@/api/types'

const AppLayout = lazy(() =>
  import('@/components/layout/AppLayout').then((m) => ({
    default: m.AppLayout,
  })),
)

const DashboardPage = lazy(() =>
  import('@/pages/DashboardPage').then((m) => ({ default: m.DashboardPage })),
)
const RepositoryPage = lazy(() =>
  import('@/pages/RepositoryPage').then((m) => ({
    default: m.RepositoryPage,
  })),
)
const CaseDetailPage = lazy(() =>
  import('@/pages/CaseDetailPage').then((m) => ({
    default: m.CaseDetailPage,
  })),
)
const CaseEditorPage = lazy(() =>
  import('@/pages/CaseEditorPage').then((m) => ({
    default: m.CaseEditorPage,
  })),
)
const RunsPage = lazy(() =>
  import('@/pages/RunsPage').then((m) => ({ default: m.RunsPage })),
)
const CreateRunPage = lazy(() =>
  import('@/pages/CreateRunPage').then((m) => ({ default: m.CreateRunPage })),
)
const ExecutionPage = lazy(() =>
  import('@/pages/ExecutionPage').then((m) => ({ default: m.ExecutionPage })),
)
const TriagePage = lazy(() =>
  import('@/pages/TriagePage').then((m) => ({ default: m.TriagePage })),
)
const PlansPage = lazy(() =>
  import('@/pages/PlansPage').then((m) => ({ default: m.PlansPage })),
)
const PlanDetailPage = lazy(() =>
  import('@/pages/PlanDetailPage').then((m) => ({
    default: m.PlanDetailPage,
  })),
)
const MilestonesPage = lazy(() =>
  import('@/pages/MilestonesPage').then((m) => ({
    default: m.MilestonesPage,
  })),
)
const MilestoneDetailPage = lazy(() =>
  import('@/pages/MilestoneDetailPage').then((m) => ({
    default: m.MilestoneDetailPage,
  })),
)
const RequirementsPage = lazy(() =>
  import('@/pages/RequirementsPage').then((m) => ({
    default: m.RequirementsPage,
  })),
)
const RequirementDetailPage = lazy(() =>
  import('@/pages/RequirementDetailPage').then((m) => ({
    default: m.RequirementDetailPage,
  })),
)
const ReportsPage = lazy(() =>
  import('@/pages/ReportsPage').then((m) => ({ default: m.ReportsPage })),
)
const AdminPage = lazy(() =>
  import('@/pages/AdminPage').then((m) => ({ default: m.AdminPage })),
)

function RootComponent() {
  return (
    <Suspense fallback={<RouteFallback />}>
      <Outlet />
    </Suspense>
  )
}

const rootRoute = createRootRoute({
  component: RootComponent,
})

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  beforeLoad: () => {
    if (localStorage.getItem('suitrun.token')) {
      throw redirect({ to: '/' })
    }
  },
  component: LoginPage,
})

const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: '_app',
  beforeLoad: () => {
    if (!localStorage.getItem('suitrun.token')) {
      throw redirect({ to: '/login' })
    }
  },
  component: AppLayout,
})

const dashboardRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/',
  component: DashboardPage,
})

const repositoryRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/repository',
  component: RepositoryPage,
})

const caseDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/cases/$caseId',
  component: CaseDetailPage,
})

const caseEditorRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/cases/$caseId/edit',
  component: CaseEditorPage,
})

const runsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/runs',
  component: RunsPage,
})

const createRunRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/runs/new',
  component: CreateRunPage,
})

const executionRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/runs/$runId',
  validateSearch: (search: Record<string, unknown>) => ({
    status: typeof search.status === 'string'
      ? (search.status as ExecutionStatus)
      : undefined,
  }),
  component: ExecutionPage,
})

const triageRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/runs/$runId/triage',
  validateSearch: (search: Record<string, unknown>) => ({
    cluster: typeof search.cluster === 'string' ? search.cluster : undefined,
  }),
  component: TriagePage,
})

const plansRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/plans',
  component: PlansPage,
})

const planDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/plans/$planId',
  component: PlanDetailPage,
})

const milestonesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/milestones',
  component: MilestonesPage,
})

const milestoneDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/milestones/$milestoneId',
  component: MilestoneDetailPage,
})

const requirementsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/requirements',
  component: RequirementsPage,
})

const requirementDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/requirements/$requirementId',
  component: RequirementDetailPage,
})

const reportsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/reports',
  component: ReportsPage,
})

const adminRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/admin',
  component: AdminPage,
})

const routeTree = rootRoute.addChildren([
  loginRoute,
  appRoute.addChildren([
    dashboardRoute,
    repositoryRoute,
    caseDetailRoute,
    caseEditorRoute,
    runsRoute,
    createRunRoute,
    executionRoute,
    triageRoute,
    plansRoute,
    planDetailRoute,
    milestonesRoute,
    milestoneDetailRoute,
    requirementsRoute,
    requirementDetailRoute,
    reportsRoute,
    adminRoute,
  ]),
])

export const router = createRouter({
  routeTree,
  defaultPreload: 'intent',
})

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router
  }
}
