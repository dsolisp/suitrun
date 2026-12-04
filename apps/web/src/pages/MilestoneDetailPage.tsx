import { useMemo } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { useWorkspace } from '@/lib/useWorkspace'

export function MilestoneDetailPage() {
  const { t } = useTranslation()
  const { milestoneId } = useParams({ from: '/_app/milestones/$milestoneId' })
  const data = useWorkspace()
  const ms = data.milestones.find((m) => m.id === milestoneId)
  const plans = useMemo(
    () => data.plans.filter((p) => p.milestoneId === milestoneId),
    [data.plans, milestoneId],
  )
  const runs = useMemo(
    () => data.runs.filter((r) => r.milestoneId === milestoneId),
    [data.runs, milestoneId],
  )

  if (!ms) {
    return (
      <div className="space-y-2 p-4">
        <Link to="/milestones" className="text-xs text-accent hover:underline">
          ← {t('nav.milestones')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  return (
    <div className="mx-auto max-w-3xl space-y-4 p-4">
      <div>
        <Link to="/milestones" className="text-xs text-accent hover:underline">
          ← {t('nav.milestones')}
        </Link>
        <div className="mt-1 flex items-center gap-2">
          <h1 className="text-lg font-semibold">{ms.name}</h1>
          <Badge>{ms.status}</Badge>
        </div>
        <p className="text-sm text-fg-muted">
          {ms.description || t('common.noDescription')}
        </p>
        <p className="mt-1 text-xs text-fg-muted">
          {ms.dueDate
            ? t('milestones.due', { date: ms.dueDate })
            : t('milestones.noDue')}{' '}
          · {ms.progressPct}%
        </p>
      </div>

      <section>
        <h2 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
          {t('nav.plans')}
        </h2>
        <div className="overflow-hidden rounded-md border border-border">
          {plans.length === 0 ? (
            <p className="p-3 text-sm text-fg-muted">{t('common.empty')}</p>
          ) : (
            plans.map((p) => (
              <Link
                key={p.id}
                to="/plans/$planId"
                params={{ planId: p.id }}
                className="flex h-9 items-center justify-between border-b border-border px-3 last:border-b-0 hover:bg-border/30"
              >
                <span className="truncate text-sm font-medium">{p.name}</span>
                <span className="text-xs text-fg-muted">
                  {p.caseIds.length} cases
                </span>
              </Link>
            ))
          )}
        </div>
      </section>

      <section>
        <h2 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
          {t('nav.runs')}
        </h2>
        <div className="overflow-hidden rounded-md border border-border">
          {runs.length === 0 ? (
            <p className="p-3 text-sm text-fg-muted">{t('common.empty')}</p>
          ) : (
            runs.map((r) => (
              <Link
                key={r.id}
                to="/runs/$runId"
                params={{ runId: r.id }}
                search={{ status: undefined }}
                className="flex h-9 items-center justify-between border-b border-border px-3 last:border-b-0 hover:bg-border/30"
              >
                <span className="truncate text-sm font-medium">{r.name}</span>
                <span className="text-xs text-fg-muted">{r.status}</span>
              </Link>
            ))
          )}
        </div>
      </section>
    </div>
  )
}
