import {
  Outlet,
  createRootRoute,
  createRoute,
  createRouter,
  redirect,
} from '@tanstack/react-router'
import { AppShell } from '@/components/layout/AppShell'
import { AdminPage } from '@/pages/AdminPage'
import { CaseDetailPage } from '@/pages/CaseDetailPage'
import { CaseEditorPage } from '@/pages/CaseEditorPage'
import { CreateRunPage } from '@/pages/CreateRunPage'
import { DashboardPage } from '@/pages/DashboardPage'
import { ExecutionPage } from '@/pages/ExecutionPage'
import { LoginPage } from '@/pages/LoginPage'
import { MilestoneDetailPage } from '@/pages/MilestoneDetailPage'
import { MilestonesPage } from '@/pages/MilestonesPage'
import { PlanDetailPage } from '@/pages/PlanDetailPage'
import { PlansPage } from '@/pages/PlansPage'
import { ReportsPage } from '@/pages/ReportsPage'
import { RepositoryPage } from '@/pages/RepositoryPage'
import { RequirementDetailPage } from '@/pages/RequirementDetailPage'
import { RequirementsPage } from '@/pages/RequirementsPage'
import { RunsPage } from '@/pages/RunsPage'
import type { ExecutionStatus } from '@/api/types'

function RootComponent() {
  return <Outlet />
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

function AppLayout() {
  return (
    <AppShell>
      <Outlet />
    </AppShell>
  )
}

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
