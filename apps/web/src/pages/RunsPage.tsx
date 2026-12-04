import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { StatusBadge } from '@/components/StatusBadge'
import type { ExecutionStatus } from '@/api/types'
import { buttonVariants } from '@/components/ui/button'
import { useWorkspace } from '@/lib/useWorkspace'

const STATUSES: ExecutionStatus[] = [
  'passed',
  'failed',
  'blocked',
  'retest',
  'untested',
]

export function RunsPage() {
  const { t } = useTranslation()
  const { runs } = useWorkspace()

  return (
    <div className="space-y-4 p-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">{t('runs.title')}</h1>
        <Link to="/runs/new" className={buttonVariants()}>
          {t('runs.create')}
        </Link>
      </div>

      {runs.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          <div className="grid h-8 grid-cols-[minmax(0,1.4fr)_120px_1fr_100px] items-center border-b border-border bg-bg px-3 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            <span>{t('runs.runName')}</span>
            <span>Status</span>
            <span>{t('runs.results')}</span>
            <span />
          </div>
          {runs.map((run) => (
            <div
              key={run.id}
              className="grid h-10 grid-cols-[minmax(0,1.4fr)_120px_1fr_100px] items-center border-b border-border px-3 last:border-b-0"
            >
              <Link
                to="/runs/$runId"
                params={{ runId: run.id }}
                search={{ status: undefined }}
                className="truncate font-medium hover:underline"
              >
                {run.name}
              </Link>
              <div className="text-xs text-fg-muted">{run.status}</div>
              <div className="flex flex-wrap gap-1">
                {STATUSES.map((s) => (
                  <Link
                    key={s}
                    to="/runs/$runId"
                    params={{ runId: run.id }}
                    search={{ status: s }}
                    className="inline-flex items-center gap-1 hover:opacity-80"
                    title={t('runs.filterByStatus', { status: s })}
                  >
                    <StatusBadge status={s} />
                    <span className="font-mono text-[11px]">{run.stats[s]}</span>
                  </Link>
                ))}
              </div>
              <Link
                to="/runs/$runId"
                params={{ runId: run.id }}
                search={{ status: undefined }}
                className="text-right text-xs text-accent hover:underline"
              >
                {t('runs.execute')}
              </Link>
            </div>
          ))}
        </div>
      )}
    </div>
  )
}
