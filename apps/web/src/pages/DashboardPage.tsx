import { useMemo } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import type { ExecutionStatus } from '@/api/types'
import { StatusBadge } from '@/components/StatusBadge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { useProject } from '@/lib/project'
import { useWorkspace } from '@/lib/useWorkspace'

const STATUSES: ExecutionStatus[] = [
  'passed',
  'failed',
  'blocked',
  'retest',
  'untested',
]

export function DashboardPage() {
  const { t } = useTranslation()
  const { project } = useProject()
  const data = useWorkspace()

  const stats = useMemo(() => {
    const openRuns = data.runs.filter((r) => r.status !== 'completed').length
    const openMilestones = data.milestones.filter(
      (m) => m.status === 'open',
    ).length
    const linked = new Set(
      data.requirements.flatMap((r) => r.linkedCaseIds),
    ).size
    const coveragePct = data.cases.length
      ? Math.round((linked / data.cases.length) * 100)
      : 0
    const latest = data.runs[0]
    const breakdown = latest?.stats ?? {
      passed: 0,
      failed: 0,
      blocked: 0,
      retest: 0,
      untested: 0,
    }
    return {
      totalCases: data.cases.length,
      openRuns,
      openMilestones,
      coveragePct,
      recentRuns: data.runs.slice(0, 5),
      breakdown,
      latestRunId: latest?.id,
    }
  }, [data])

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
                {stats.totalCases}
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
                {stats.openRuns}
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
                {stats.openMilestones}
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
                {stats.coveragePct}%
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
            {stats.recentRuns.length === 0 ? (
              <p className="px-4 py-3 text-sm text-fg-muted">
                {t('common.empty')}
              </p>
            ) : (
              stats.recentRuns.map((run) => (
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
              stats.latestRunId ? (
                <Link
                  key={status}
                  to="/runs/$runId"
                  params={{ runId: stats.latestRunId }}
                  search={{ status }}
                  className="flex h-8 items-center justify-between rounded-md px-1 hover:bg-border/30"
                >
                  <StatusBadge status={status} />
                  <span className="font-mono text-sm">
                    {stats.breakdown[status]}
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
    </div>
  )
}
