import {
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query'
import type { Schemas } from '@suitrun/api-client'
import { api } from '@/api/client'

const PAGE = { limit: 200, offset: 0 } as const

export const keys = {
  projects: ['projects'] as const,
  folders: (projectId: string) => ['folders', projectId] as const,
  cases: (projectId: string, folderId?: string | null) =>
    ['cases', projectId, folderId ?? 'all'] as const,
  case: (id: string) => ['case', id] as const,
  caseVersions: (id: string) => ['case', id, 'versions'] as const,
  caseHistory: (id: string) => ['case', id, 'history'] as const,
  runs: (projectId: string) => ['runs', projectId] as const,
  run: (id: string) => ['run', id] as const,
  runTests: (id: string) => ['run', id, 'tests'] as const,
  runSummary: (id: string) => ['run', id, 'summary'] as const,
  runCompare: (id: string, base: string) =>
    ['run', id, 'compare', base] as const,
  runClusters: (id: string) => ['run', id, 'clusters'] as const,
  cluster: (id: string) => ['cluster', id] as const,
  similarClusters: (id: string) => ['cluster', id, 'similar'] as const,
  projectSummary: (projectId: string) =>
    ['project', projectId, 'summary'] as const,
  plans: (projectId: string) => ['plans', projectId] as const,
  plan: (id: string) => ['plan', id] as const,
  milestones: (projectId: string) => ['milestones', projectId] as const,
  milestone: (id: string) => ['milestone', id] as const,
  requirements: (projectId: string) => ['requirements', projectId] as const,
  requirement: (id: string) => ['requirement', id] as const,
  users: ['users'] as const,
  oidc: ['integrations', 'oidc'] as const,
  github: ['integrations', 'github'] as const,
  webhooks: (projectId: string) => ['webhooks', projectId] as const,
}

export function useProjects() {
  return useQuery({
    queryKey: keys.projects,
    queryFn: () => api.listProjects(PAGE),
  })
}

export function useFolders(projectId: string) {
  return useQuery({
    queryKey: keys.folders(projectId),
    queryFn: () => api.listFolders(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function useCases(projectId: string, folderId?: string | null) {
  return useQuery({
    queryKey: keys.cases(projectId, folderId),
    queryFn: () =>
      api.listCases(projectId, {
        ...PAGE,
        folder_id: folderId ?? undefined,
      }),
    enabled: Boolean(projectId),
  })
}

export function useCase(caseId: string) {
  return useQuery({
    queryKey: keys.case(caseId),
    queryFn: () => api.getCase(caseId),
    enabled: Boolean(caseId),
  })
}

export function useCaseVersions(caseId: string) {
  return useQuery({
    queryKey: keys.caseVersions(caseId),
    queryFn: () => api.listCaseVersions(caseId, PAGE),
    enabled: Boolean(caseId),
  })
}

export function useCaseHistory(caseId: string) {
  return useQuery({
    queryKey: keys.caseHistory(caseId),
    queryFn: () => api.getCaseHistory(caseId, { limit: 20 }),
    enabled: Boolean(caseId),
  })
}

export function useUpdateCase(caseId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: async (input: {
      patch: Schemas['UpdateCase']
      version?: Schemas['CreateCaseVersion']
    }) => {
      const updated = await api.updateCase(caseId, input.patch)
      if (input.version) {
        await api.createCaseVersion(caseId, input.version)
      }
      return updated
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.case(caseId) })
      void qc.invalidateQueries({ queryKey: ['cases'] })
      void qc.invalidateQueries({ queryKey: keys.caseVersions(caseId) })
    },
  })
}

export function useRuns(projectId: string) {
  return useQuery({
    queryKey: keys.runs(projectId),
    queryFn: () => api.listRuns(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function useRun(runId: string) {
  return useQuery({
    queryKey: keys.run(runId),
    queryFn: () => api.getRun(runId),
    enabled: Boolean(runId),
  })
}

export function useRunTests(runId: string) {
  return useQuery({
    queryKey: keys.runTests(runId),
    queryFn: () => api.listRunTests(runId, PAGE),
    enabled: Boolean(runId),
  })
}

export function useRunSummary(runId: string) {
  return useQuery({
    queryKey: keys.runSummary(runId),
    queryFn: () => api.runReportSummary(runId),
    enabled: Boolean(runId),
  })
}

export function useRunCompare(runId: string, base: string) {
  return useQuery({
    queryKey: keys.runCompare(runId, base),
    queryFn: () => api.compareRuns(runId, base, PAGE),
    enabled: Boolean(runId && base),
  })
}

export function useRunClusters(
  runId: string,
  opts?: { pollWhenEmpty?: boolean },
) {
  return useQuery({
    queryKey: keys.runClusters(runId),
    queryFn: () => api.listRunClusters(runId, PAGE),
    enabled: Boolean(runId),
    refetchInterval: (q) => {
      if (!opts?.pollWhenEmpty) return false
      const items = q.state.data?.items
      return !items || items.length === 0 ? 3000 : false
    },
  })
}

export function useCluster(clusterId: string) {
  return useQuery({
    queryKey: keys.cluster(clusterId),
    queryFn: () => api.getCluster(clusterId),
    enabled: Boolean(clusterId),
  })
}

export function useSimilarClusters(clusterId: string) {
  return useQuery({
    queryKey: keys.similarClusters(clusterId),
    queryFn: () => api.listSimilarClusters(clusterId, 5),
    enabled: Boolean(clusterId),
  })
}

function useClusterMutation<TBody>(
  runId: string,
  mutationFn: (input: { clusterId: string; body: TBody }) => Promise<unknown>,
) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn,
    onSuccess: (_data, input) => {
      void qc.invalidateQueries({ queryKey: keys.cluster(input.clusterId) })
      void qc.invalidateQueries({ queryKey: keys.runClusters(runId) })
    },
  })
}

export function useOverrideClusterLabel(runId: string) {
  return useClusterMutation<Schemas['OverrideClusterLabel']>(
    runId,
    ({ clusterId, body }) => api.overrideClusterLabel(clusterId, body),
  )
}

export function useOverrideVisual(runId: string, clusterId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: {
      resultId: string
      body: Schemas['OverrideVisual']
    }) => api.overrideVisual(input.resultId, input.body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.cluster(clusterId) })
      void qc.invalidateQueries({ queryKey: keys.runClusters(runId) })
    },
  })
}

export function useCreateClusterDefect(runId: string) {
  return useClusterMutation<Schemas['CreateClusterDefect']>(
    runId,
    ({ clusterId, body }) => api.createClusterDefect(clusterId, body),
  )
}

export function useCreateClusterGithubIssue(runId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: { clusterId: string }) =>
      api.createClusterGithubIssue(input.clusterId),
    onSuccess: (_data, input) => {
      void qc.invalidateQueries({ queryKey: keys.cluster(input.clusterId) })
      void qc.invalidateQueries({ queryKey: keys.runClusters(runId) })
    },
  })
}

export function useSuggestQuarantine(runId: string) {
  return useClusterMutation<Schemas['CreateClusterQuarantine']>(
    runId,
    ({ clusterId, body }) => api.suggestClusterQuarantine(clusterId, body),
  )
}

export function useProjectSummary(projectId: string) {
  return useQuery({
    queryKey: keys.projectSummary(projectId),
    queryFn: () => api.projectReportSummary(projectId),
    enabled: Boolean(projectId),
  })
}

export function useCreateRun(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['CreateRun']) => api.createRun(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.runs(projectId) })
    },
  })
}

export function useRecordResult(runId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (input: {
      testId: string
      body: Schemas['CreateResult']
    }) => api.createResult(input.testId, input.body),
    onMutate: async (input) => {
      await qc.cancelQueries({ queryKey: keys.runTests(runId) })
      const prev = qc.getQueryData<Schemas['Page_TestInRun']>(
        keys.runTests(runId),
      )
      if (prev) {
        qc.setQueryData(keys.runTests(runId), {
          ...prev,
          items: prev.items.map((t) =>
            t.id === input.testId
              ? { ...t, latest_status: input.body.status }
              : t,
          ),
        })
      }
      return { prev }
    },
    onError: (_err, _input, ctx) => {
      if (ctx?.prev) qc.setQueryData(keys.runTests(runId), ctx.prev)
    },
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.runTests(runId) })
      void qc.invalidateQueries({ queryKey: keys.runSummary(runId) })
    },
  })
}

export function usePlans(projectId: string) {
  return useQuery({
    queryKey: keys.plans(projectId),
    queryFn: () => api.listPlans(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function usePlan(planId: string) {
  return useQuery({
    queryKey: keys.plan(planId),
    queryFn: () => api.getPlan(planId),
    enabled: Boolean(planId),
  })
}

export function useCreatePlan(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['CreatePlan']) =>
      api.createPlan(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.plans(projectId) })
    },
  })
}

export function useMilestones(projectId: string) {
  return useQuery({
    queryKey: keys.milestones(projectId),
    queryFn: () => api.listMilestones(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function useMilestone(milestoneId: string) {
  return useQuery({
    queryKey: keys.milestone(milestoneId),
    queryFn: () => api.getMilestone(milestoneId),
    enabled: Boolean(milestoneId),
  })
}

export function useCreateMilestone(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['CreateMilestone']) =>
      api.createMilestone(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.milestones(projectId) })
    },
  })
}

export function useRequirements(projectId: string) {
  return useQuery({
    queryKey: keys.requirements(projectId),
    queryFn: () => api.listRequirements(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function useRequirement(requirementId: string) {
  return useQuery({
    queryKey: keys.requirement(requirementId),
    queryFn: () => api.getRequirement(requirementId),
    enabled: Boolean(requirementId),
  })
}

export function useCreateRequirement(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['CreateRequirement']) =>
      api.createRequirement(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.requirements(projectId) })
    },
  })
}

export function useLinkRequirementCases(requirementId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (caseIds: string[]) =>
      api.linkRequirementCases(requirementId, { case_ids: caseIds }),
    onSuccess: () => {
      void qc.invalidateQueries({
        queryKey: keys.requirement(requirementId),
      })
      void qc.invalidateQueries({ queryKey: ['requirements'] })
    },
  })
}

export function useUsers() {
  return useQuery({
    queryKey: keys.users,
    queryFn: () => api.listUsers(PAGE),
  })
}

export function usePatchUser() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({
      id,
      ...body
    }: { id: string } & Schemas['PatchUser']) => api.patchUser(id, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.users })
    },
  })
}

export function useOidcStatus() {
  return useQuery({
    queryKey: keys.oidc,
    queryFn: async () => {
      const raw = await api.oidcStatus()
      return (raw ?? { enabled: false }) as {
        enabled?: boolean
        issuer?: string | null
        client_id?: string | null
      }
    },
  })
}

export function useGithubStatus() {
  return useQuery({
    queryKey: keys.github,
    queryFn: async () => {
      const raw = await api.githubStatus()
      return (raw ?? { enabled: false }) as { enabled?: boolean }
    },
  })
}

export function useUpdateProject(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['UpdateProject']) =>
      api.updateProject(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.projects })
    },
  })
}

export function useWebhooks(projectId: string) {
  return useQuery({
    queryKey: keys.webhooks(projectId),
    queryFn: () => api.listWebhooks(projectId, PAGE),
    enabled: Boolean(projectId),
  })
}

export function useCreateWebhook(projectId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (body: Schemas['CreateWebhook']) =>
      api.createWebhook(projectId, body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.webhooks(projectId) })
    },
  })
}

/** Parse run/project summary `by_status` / `tests_by_status` maps. */
export function statusCounts(raw: unknown): Record<string, number> {
  if (!raw || typeof raw !== 'object') return {}
  const out: Record<string, number> = {}
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    const n = typeof v === 'number' ? v : Number(v)
    if (!Number.isNaN(n)) out[k] = n
  }
  return out
}
