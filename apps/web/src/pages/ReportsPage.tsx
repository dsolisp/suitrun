import { useState } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { statusCounts, useRunSummary, useRuns } from '@/api/queries'
import type { ExecutionStatus } from '@/api/types'
import { StatusBadge } from '@/components/StatusBadge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { useProject } from '@/lib/project'

const STATUSES: ExecutionStatus[] = [
  'passed',
  'failed',
  'blocked',
  'retest',
  'untested',
]

export function ReportsPage() {
  const { t } = useTranslation()
  const { projectId } = useProject()
  const { data, isLoading } = useRuns(projectId)
  const runs = data?.items ?? []
  const [pickedId, setPickedId] = useState('')
  const run =
    runs.find((r) => r.id === pickedId) ?? runs[0] ?? null
  const summary = useRunSummary(run?.id ?? '')
  const counts = statusCounts(summary.data?.by_status)
  const total = STATUSES.reduce((sum, s) => sum + (counts[s] ?? 0), 0)

  return (
    <div className="space-y-4 p-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <h1 className="text-lg font-semibold">{t('reports.title')}</h1>
        <div className="space-y-1">
          <Label htmlFor="report-run">{t('nav.runs')}</Label>
          <Select
            id="report-run"
            className="min-w-[240px]"
            value={run?.id ?? ''}
            onChange={(e) => setPickedId(e.target.value)}
          >
            {runs.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name}
              </option>
            ))}
          </Select>
        </div>
      </div>

      {isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : !run ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <>
          <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-5">
            {STATUSES.map((status) => {
              const count = counts[status] ?? 0
              const pct = total ? Math.round((count / total) * 100) : 0
              return (
                <Link
                  key={status}
                  to="/runs/$runId"
                  params={{ runId: run.id }}
                  search={{ status }}
                  className="block"
                >
                  <Card className="transition hover:bg-border/20">
                    <CardContent className="py-3">
                      <StatusBadge status={status} />
                      <div className="mt-2 text-2xl font-semibold">
                        {count}
                      </div>
                      <div className="text-xs text-fg-muted">{pct}%</div>
                    </CardContent>
                  </Card>
                </Link>
              )
            })}
          </div>

          <Card>
            <CardHeader>
              <CardTitle>{t('reports.distribution')}</CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
              {STATUSES.map((status) => {
                const count = counts[status] ?? 0
                const pct = total ? (count / total) * 100 : 0
                return (
                  <Link
                    key={status}
                    to="/runs/$runId"
                    params={{ runId: run.id }}
                    search={{ status }}
                    className="block space-y-1 rounded-md p-1 hover:bg-border/20"
                  >
                    <div className="flex justify-between text-xs">
                      <StatusBadge status={status} />
                      <span className="font-mono">
                        {count}/{total}
                      </span>
                    </div>
                    <div className="h-2 overflow-hidden rounded-full bg-border">
                      <div
                        className="h-full"
                        style={{
                          width: `${pct}%`,
                          background: `var(--status-${status})`,
                        }}
                      />
                    </div>
                  </Link>
                )
              })}
            </CardContent>
          </Card>
        </>
      )}
    </div>
  )
}
