import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { StatusBadge } from '@/components/StatusBadge'
import { buttonVariants } from '@/components/ui/button'
import { statusCounts, useRunSummary, useRuns } from '@/api/queries'
import type { ExecutionStatus } from '@/api/types'
import { useProject } from '@/lib/project'

const STATUSES: ExecutionStatus[] = [
  'passed',
  'failed',
  'blocked',
  'retest',
  'untested',
]

function RunRow({
  runId,
  name,
  status,
}: {
  runId: string
  name: string
  status: string
}) {
  const { t } = useTranslation()
  const { data: summary } = useRunSummary(runId)
  const counts = statusCounts(summary?.by_status)

  return (
    <div className="grid h-10 grid-cols-[minmax(0,1.4fr)_120px_1fr_140px] items-center border-b border-border px-3 last:border-b-0">
      <Link
        to="/runs/$runId"
        params={{ runId }}
        search={{ status: undefined }}
        className="truncate font-medium hover:underline"
      >
        {name}
      </Link>
      <div className="text-xs text-fg-muted">{status}</div>
      <div className="flex flex-wrap gap-1">
        {STATUSES.map((s) => (
          <Link
            key={s}
            to="/runs/$runId"
            params={{ runId }}
            search={{ status: s }}
            className="inline-flex items-center gap-1 hover:opacity-80"
            title={t('runs.filterByStatus', { status: s })}
          >
            <StatusBadge status={s} />
            <span className="font-mono text-[11px]">{counts[s] ?? 0}</span>
          </Link>
        ))}
      </div>
      <div className="flex justify-end gap-3 text-xs">
        <Link
          to="/runs/$runId/triage"
          params={{ runId }}
          search={{ cluster: undefined }}
          className="text-accent hover:underline"
        >
          {t('triage.open')}
        </Link>
        <Link
          to="/runs/$runId"
          params={{ runId }}
          search={{ status: undefined }}
          className="text-accent hover:underline"
        >
          {t('runs.execute')}
        </Link>
      </div>
    </div>
  )
}

export function RunsPage() {
  const { t } = useTranslation()
  const { projectId } = useProject()
  const { data, isLoading, isError } = useRuns(projectId)
  const runs = data?.items ?? []

  return (
    <div className="space-y-4 p-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">{t('runs.title')}</h1>
        <Link to="/runs/new" className={buttonVariants()}>
          {t('runs.create')}
        </Link>
      </div>

      {isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : isError ? (
        <p className="text-sm text-status-failed">{t('common.empty')}</p>
      ) : runs.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          <div className="grid h-8 grid-cols-[minmax(0,1.4fr)_120px_1fr_140px] items-center border-b border-border bg-bg px-3 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            <span>{t('runs.runName')}</span>
            <span>Status</span>
            <span>{t('runs.results')}</span>
            <span />
          </div>
          {runs.map((run) => (
            <RunRow
              key={run.id}
              runId={run.id}
              name={run.name}
              status={run.status}
            />
          ))}
        </div>
      )}
    </div>
  )
}
