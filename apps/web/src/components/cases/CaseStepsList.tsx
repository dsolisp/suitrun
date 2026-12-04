import { useTranslation } from 'react-i18next'
import type { TestStep } from '@/api/types'
import { StepFieldImages } from '@/components/cases/StepFieldImages'
import { cn } from '@/lib/utils'

type CaseStepsListProps = {
  steps: TestStep[]
  compact?: boolean
}

export function CaseStepsList({ steps, compact = false }: CaseStepsListProps) {
  const { t } = useTranslation()

  if (steps.length === 0) {
    return <p className="text-sm text-fg-muted">{t('common.empty')}</p>
  }

  return (
    <div
      className={cn(
        'overflow-hidden rounded-md border border-border',
        compact && 'text-xs',
      )}
    >
      {!compact && (
        <div className="grid grid-cols-[40px_1fr_1fr] gap-2 border-b border-border bg-bg px-3 py-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
          <span>#</span>
          <span>{t('caseEditor.action')}</span>
          <span>{t('caseEditor.expected')}</span>
        </div>
      )}
      <ol>
        {steps.map((step) => (
          <li
            key={step.id}
            className={cn(
              'grid gap-2 border-b border-border last:border-b-0',
              compact
                ? 'grid-cols-1 px-2 py-2 sm:grid-cols-[28px_1fr_1fr]'
                : 'grid-cols-[40px_1fr_1fr] px-3 py-3',
            )}
          >
            <div
              className={cn(
                'font-mono text-fg-muted',
                compact ? 'text-[11px]' : 'text-xs',
              )}
            >
              {step.index}
            </div>
            <div className="min-w-0">
              {compact && (
                <div className="mb-0.5 text-[10px] font-medium uppercase tracking-wide text-fg-muted">
                  {t('caseEditor.action')}
                </div>
              )}
              <div className={cn('leading-snug', !compact && 'text-sm')}>
                {step.action}
              </div>
              <StepFieldImages
                attachments={step.actionAttachments}
                compact={compact}
              />
            </div>
            <div className="min-w-0">
              {compact && (
                <div className="mb-0.5 text-[10px] font-medium uppercase tracking-wide text-fg-muted">
                  {t('caseEditor.expected')}
                </div>
              )}
              <div
                className={cn(
                  'leading-snug text-fg-muted',
                  !compact && 'text-sm',
                )}
              >
                {step.expected}
              </div>
              <StepFieldImages
                attachments={step.expectedAttachments}
                compact={compact}
              />
            </div>
          </li>
        ))}
      </ol>
    </div>
  )
}
