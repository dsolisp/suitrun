import { useMemo } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useMilestone, usePlans } from '@/api/queries'
import { Badge } from '@/components/ui/badge'
import { useProject } from '@/lib/project'

export function MilestoneDetailPage() {
  const { t } = useTranslation()
  const { milestoneId } = useParams({ from: '/_app/milestones/$milestoneId' })
  const { projectId } = useProject()
  const { data: ms, isLoading } = useMilestone(milestoneId)
  const plansQuery = usePlans(projectId)
  const plans = useMemo(
    () =>
      (plansQuery.data?.items ?? []).filter(
        (p) => p.milestone_id === milestoneId,
      ),
    [plansQuery.data?.items, milestoneId],
  )

  if (isLoading) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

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
          <Badge>{ms.is_completed ? 'closed' : 'open'}</Badge>
        </div>
        <p className="text-sm text-fg-muted">
          {ms.description || t('common.noDescription')}
        </p>
        <p className="mt-1 text-xs text-fg-muted">
          {ms.due_on
            ? t('milestones.due', { date: ms.due_on })
            : t('milestones.noDue')}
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
              </Link>
            ))
          )}
        </div>
      </section>
    </div>
  )
}
