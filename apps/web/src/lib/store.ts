import {
  MOCK_CASES,
  MOCK_MILESTONES,
  MOCK_PLANS,
  MOCK_REQUIREMENTS,
  MOCK_RUN_CASES,
  MOCK_RUNS,
  MOCK_USER,
} from '@/api/mock'
import type {
  Attachment,
  ExecutionStatus,
  Milestone,
  Requirement,
  RunCase,
  TestCase,
  TestPlan,
  TestRun,
  TestStep,
} from '@/api/types'

const STORAGE_KEY = 'suitrun.workspace.v1'

export type WorkspaceState = {
  cases: TestCase[]
  runs: TestRun[]
  runCases: RunCase[]
  plans: TestPlan[]
  milestones: Milestone[]
  requirements: Requirement[]
}

function seed(): WorkspaceState {
  return {
    cases: structuredClone(MOCK_CASES),
    runs: structuredClone(MOCK_RUNS),
    runCases: structuredClone(MOCK_RUN_CASES),
    plans: structuredClone(MOCK_PLANS),
    milestones: structuredClone(MOCK_MILESTONES),
    requirements: structuredClone(MOCK_REQUIREMENTS),
  }
}

function load(): WorkspaceState {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return seed()
    const parsed = JSON.parse(raw) as Partial<WorkspaceState>
    const base = seed()
    return {
      cases: parsed.cases?.length ? parsed.cases : base.cases,
      runs: parsed.runs?.length ? parsed.runs : base.runs,
      runCases: parsed.runCases?.length ? parsed.runCases : base.runCases,
      plans: parsed.plans?.length ? parsed.plans : base.plans,
      milestones: parsed.milestones?.length
        ? parsed.milestones
        : base.milestones,
      requirements: parsed.requirements?.length
        ? parsed.requirements
        : base.requirements,
    }
  } catch {
    return seed()
  }
}

let state = load()
const listeners = new Set<() => void>()

function emit() {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(state))
  } catch {
    // Quota / private mode — keep in-memory state.
  }
  listeners.forEach((l) => l())
}

function setState(updater: (prev: WorkspaceState) => WorkspaceState) {
  state = updater(state)
  emit()
}

export function getWorkspace(): WorkspaceState {
  return state
}

export function subscribeWorkspace(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function resetWorkspace() {
  state = seed()
  emit()
}

function reindexSteps(steps: TestStep[]): TestStep[] {
  return steps.map((step, i) => ({ ...step, index: i + 1 }))
}

function computeRunStats(runId: string, runCases: RunCase[]) {
  const stats: Record<ExecutionStatus, number> = {
    passed: 0,
    failed: 0,
    blocked: 0,
    retest: 0,
    untested: 0,
  }
  for (const item of runCases.filter((rc) => rc.runId === runId)) {
    stats[item.status] += 1
  }
  return stats
}

export const workspace = {
  getCase(caseId: string) {
    return state.cases.find((c) => c.id === caseId) ?? null
  },

  updateCase(
    caseId: string,
    patch: Partial<
      Pick<
        TestCase,
        'title' | 'precondition' | 'priority' | 'status' | 'tags' | 'steps' | 'attachments'
      >
    >,
  ) {
    setState((prev) => ({
      ...prev,
      cases: prev.cases.map((c) =>
        c.id === caseId
          ? {
              ...c,
              ...patch,
              steps: patch.steps ? reindexSteps(patch.steps) : c.steps,
              updatedAt: new Date().toISOString(),
              versions: [
                {
                  id: `v-${caseId}-${Date.now()}`,
                  version: (c.versions[0]?.version ?? 0) + 1,
                  createdAt: new Date().toISOString(),
                  createdBy: MOCK_USER.displayName,
                  summary: 'Updated from case editor',
                },
                ...c.versions,
              ],
            }
          : c,
      ),
    }))
    return workspace.getCase(caseId)
  },

  createRun(input: {
    name: string
    planId?: string
    milestoneId?: string
    caseIds: string[]
  }) {
    const id = `run-${Date.now()}`
    const cases = state.cases.filter((c) => input.caseIds.includes(c.id))
    const run: TestRun = {
      id,
      projectId: 'p-1',
      name: input.name,
      planId: input.planId || undefined,
      milestoneId: input.milestoneId || undefined,
      assigneeId: MOCK_USER.id,
      status: 'in_progress',
      createdAt: new Date().toISOString(),
      stats: {
        passed: 0,
        failed: 0,
        blocked: 0,
        retest: 0,
        untested: cases.length,
      },
    }
    const runCases: RunCase[] = cases.map((c, i) => ({
      id: `rc-${id}-${i + 1}`,
      runId: id,
      caseId: c.id,
      caseKey: c.key,
      title: c.title,
      status: 'untested',
      assigneeId: MOCK_USER.id,
      evidence: [],
    }))
    setState((prev) => ({
      ...prev,
      runs: [run, ...prev.runs],
      runCases: [...runCases, ...prev.runCases],
    }))
    return run
  },

  getRun(runId: string) {
    return state.runs.find((r) => r.id === runId) ?? null
  },

  listRunCases(runId: string) {
    return state.runCases.filter((rc) => rc.runId === runId)
  },

  updateRunCase(
    runCaseId: string,
    patch: Partial<
      Pick<RunCase, 'status' | 'comment' | 'assigneeId' | 'evidence'>
    >,
  ) {
    setState((prev) => {
      const runCases = prev.runCases.map((rc) =>
        rc.id === runCaseId ? { ...rc, ...patch } : rc,
      )
      const target = runCases.find((rc) => rc.id === runCaseId)
      if (!target) return prev
      const runs = prev.runs.map((run) =>
        run.id === target.runId
          ? { ...run, stats: computeRunStats(run.id, runCases) }
          : run,
      )
      return { ...prev, runCases, runs }
    })
  },

  upsertPlan(plan: TestPlan) {
    setState((prev) => {
      const exists = prev.plans.some((p) => p.id === plan.id)
      return {
        ...prev,
        plans: exists
          ? prev.plans.map((p) => (p.id === plan.id ? plan : p))
          : [plan, ...prev.plans],
      }
    })
  },

  upsertMilestone(ms: Milestone) {
    setState((prev) => {
      const exists = prev.milestones.some((m) => m.id === ms.id)
      return {
        ...prev,
        milestones: exists
          ? prev.milestones.map((m) => (m.id === ms.id ? ms : m))
          : [ms, ...prev.milestones],
      }
    })
  },

  upsertRequirement(req: Requirement) {
    setState((prev) => {
      const exists = prev.requirements.some((r) => r.id === req.id)
      return {
        ...prev,
        requirements: exists
          ? prev.requirements.map((r) => (r.id === req.id ? req : r))
          : [req, ...prev.requirements],
      }
    })
  },

  linkCasesToPlan(planId: string, caseIds: string[]) {
    setState((prev) => ({
      ...prev,
      plans: prev.plans.map((p) =>
        p.id === planId
          ? {
              ...p,
              caseIds: [...new Set([...p.caseIds, ...caseIds])],
              updatedAt: new Date().toISOString(),
            }
          : p,
      ),
    }))
  },

  linkCasesToRequirement(reqId: string, caseIds: string[]) {
    setState((prev) => ({
      ...prev,
      requirements: prev.requirements.map((r) =>
        r.id === reqId
          ? {
              ...r,
              linkedCaseIds: [...new Set([...r.linkedCaseIds, ...caseIds])],
            }
          : r,
      ),
    }))
  },
}

export type { Attachment }
