import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useMilestone, usePlan } from '@/api/queries'

export function PlanDetailPage() {
  const { t } = useTranslation()
  const { planId } = useParams({ from: '/_app/plans/$planId' })
  const { data: plan, isLoading } = usePlan(planId)
  const milestoneQuery = useMilestone(plan?.milestone_id ?? '')

  if (isLoading) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

  if (!plan) {
    return (
      <div className="space-y-2 p-4">
        <Link to="/plans" className="text-xs text-accent hover:underline">
          ← {t('nav.plans')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  const milestone = milestoneQuery.data

  return (
    <div className="mx-auto max-w-3xl space-y-4 p-4">
      <div>
        <Link to="/plans" className="text-xs text-accent hover:underline">
          ← {t('nav.plans')}
        </Link>
        <h1 className="text-lg font-semibold">{plan.name}</h1>
        <p className="text-sm text-fg-muted">
          {plan.description || t('common.noDescription')}
        </p>
        {milestone && (
          <Link
            to="/milestones/$milestoneId"
            params={{ milestoneId: milestone.id }}
            className="mt-1 inline-block text-xs text-accent hover:underline"
          >
            {milestone.name}
          </Link>
        )}
      </div>
    </div>
  )
}
