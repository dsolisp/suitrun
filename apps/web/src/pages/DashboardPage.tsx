import { useState } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import {
  statusCounts,
  useMilestones,
  useProjectSummary,
  useRequirements,
  useRuns,
  useUpdateProject,
} from '@/api/queries'
import type { ExecutionStatus } from '@/api/types'
import { StatusBadge } from '@/components/StatusBadge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { serverErrorDetail } from '@/lib/api-error'
import { useAuth, userCan } from '@/lib/auth'
import { useProject } from '@/lib/project'

const STATUSES: ExecutionStatus[] = [
  'passed',
  'failed',
  'blocked',
  'retest',
  'untested',
]

export function DashboardPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { project, projectId } = useProject()
  const summary = useProjectSummary(projectId)
  const runsQuery = useRuns(projectId)
  const milestonesQuery = useMilestones(projectId)
  const requirementsQuery = useRequirements(projectId)
  const updateProject = useUpdateProject(projectId)
  const [githubRepoDraft, setGithubRepoDraft] = useState<string | null>(null)
  const [settingsMsg, setSettingsMsg] = useState<{
    kind: 'ok' | 'err'
    text: string
  } | null>(null)
  const canManageProject = userCan(user, 'project.manage')

  const runs = runsQuery.data?.items ?? []
  const openRuns = runs.filter((r) => r.status !== 'closed').length
  const openMilestones = (milestonesQuery.data?.items ?? []).filter(
    (m) => !m.is_completed,
  ).length
  const caseCount = summary.data?.case_count ?? 0
  const requirements = requirementsQuery.data?.items ?? []
  const linked = new Set(requirements.flatMap((r) => r.case_ids ?? [])).size
  const coveragePct = caseCount ? Math.round((linked / caseCount) * 100) : 0
  const recentRuns = runs.slice(0, 5)
  const latest = runs[0]
  const breakdown = statusCounts(summary.data?.tests_by_status)

  if (!project) {
    return (
      <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
    )
  }

  const githubRepoValue =
    githubRepoDraft ?? project.github_repo ?? ''

  return (
    <div className="space-y-4 p-4">
      <div>
        <h1 className="text-lg font-semibold">{t('dashboard.title')}</h1>
        <p className="text-xs text-fg-muted">
          {project.key} · {project.name}
        </p>
      </div>

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <Link to="/repository" className="block">
          <Card className="transition hover:bg-border/20">
            <CardContent className="py-3">
              <div className="text-xs text-fg-muted">{t('dashboard.cases')}</div>
              <div className="mt-1 text-2xl font-semibold tracking-tight">
                {caseCount}
              </div>
            </CardContent>
          </Card>
        </Link>
        <Link to="/runs" className="block">
          <Card className="transition hover:bg-border/20">
            <CardContent className="py-3">
              <div className="text-xs text-fg-muted">
                {t('dashboard.openRuns')}
              </div>
              <div className="mt-1 text-2xl font-semibold tracking-tight">
                {openRuns}
              </div>
            </CardContent>
          </Card>
        </Link>
        <Link to="/milestones" className="block">
          <Card className="transition hover:bg-border/20">
            <CardContent className="py-3">
              <div className="text-xs text-fg-muted">
                {t('dashboard.milestones')}
              </div>
              <div className="mt-1 text-2xl font-semibold tracking-tight">
                {openMilestones}
              </div>
            </CardContent>
          </Card>
        </Link>
        <Link to="/requirements" className="block">
          <Card className="transition hover:bg-border/20">
            <CardContent className="py-3">
              <div className="text-xs text-fg-muted">
                {t('dashboard.coverage')}
              </div>
              <div className="mt-1 text-2xl font-semibold tracking-tight">
                {coveragePct}%
              </div>
            </CardContent>
          </Card>
        </Link>
      </div>

      <div className="grid gap-3 lg:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle>{t('dashboard.recentRuns')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-1 p-0">
            {recentRuns.length === 0 ? (
              <p className="px-4 py-3 text-sm text-fg-muted">
                {t('common.empty')}
              </p>
            ) : (
              recentRuns.map((run) => (
                <Link
                  key={run.id}
                  to="/runs/$runId"
                  params={{ runId: run.id }}
                  search={{ status: undefined }}
                  className="flex h-8 items-center justify-between border-t border-border px-4 hover:bg-border/30"
                >
                  <span className="truncate">{run.name}</span>
                  <span className="text-xs text-fg-muted">{run.status}</span>
                </Link>
              ))
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>{t('dashboard.breakdown')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-2">
            {STATUSES.map((status) =>
              latest ? (
                <Link
                  key={status}
                  to="/runs/$runId"
                  params={{ runId: latest.id }}
                  search={{ status }}
                  className="flex h-8 items-center justify-between rounded-md px-1 hover:bg-border/30"
                >
                  <StatusBadge status={status} />
                  <span className="font-mono text-sm">
                    {breakdown[status] ?? 0}
                  </span>
                </Link>
              ) : (
                <div
                  key={status}
                  className="flex h-8 items-center justify-between"
                >
                  <StatusBadge status={status} />
                  <span className="font-mono text-sm">0</span>
                </div>
              ),
            )}
          </CardContent>
        </Card>
      </div>

      {canManageProject ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('dashboard.projectSettings')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-3">
            <div className="space-y-1">
              <Label htmlFor="github-repo">{t('admin.githubRepo')}</Label>
              <p className="text-xs text-fg-muted">{t('admin.githubRepoHint')}</p>
              <div className="flex flex-wrap gap-2">
                <Input
                  id="github-repo"
                  className="max-w-sm font-mono"
                  placeholder="owner/name"
                  value={githubRepoValue}
                  onChange={(e) => {
                    setSettingsMsg(null)
                    setGithubRepoDraft(e.target.value)
                  }}
                />
                <Button
                  type="button"
                  size="sm"
                  disabled={updateProject.isPending}
                  onClick={() => {
                    const next = githubRepoValue.trim()
                    setSettingsMsg(null)
                    updateProject.mutate(
                      { github_repo: next },
                      {
                        onSuccess: () => {
                          setGithubRepoDraft(null)
                          setSettingsMsg({
                            kind: 'ok',
                            text: t('dashboard.projectSettingsSaved'),
                          })
                        },
                        onError: (err) => {
                          setSettingsMsg({
                            kind: 'err',
                            text: serverErrorDetail(
                              err,
                              t('dashboard.projectSettingsSaveFailed'),
                            ),
                          })
                        },
                      },
                    )
                  }}
                >
                  {t('admin.githubRepoSave')}
                </Button>
              </div>
              {settingsMsg ? (
                <p
                  className={
                    settingsMsg.kind === 'err'
                      ? 'text-sm text-status-failed'
                      : 'text-sm text-fg-muted'
                  }
                  role={settingsMsg.kind === 'err' ? 'alert' : undefined}
                >
                  {settingsMsg.text}
                </p>
              ) : null}
            </div>
          </CardContent>
        </Card>
      ) : null}
    </div>
  )
}
