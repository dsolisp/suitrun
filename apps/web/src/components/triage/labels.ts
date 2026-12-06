import type { TFunction } from 'i18next'
import type { Schemas } from '@suitrun/api-client'

/** Every `labeling::Label` variant (snake_case). */
export const LABELS = [
  'product_bug',
  'automation_issue',
  'environment',
  'flaky',
] as const satisfies readonly Schemas['Label'][]

export type LabelValue = (typeof LABELS)[number]

type Cluster = Schemas['ClusterRecord']

export function labelCaption(c: Cluster, t: TFunction) {
  if (c.effective_label) {
    const conf =
      c.label_confidence != null
        ? ` (${Math.round(c.label_confidence * 100)}%)`
        : ''
    const src =
      c.label_source === 'human' ? t('triage.human') : t('triage.model')
    return `${c.effective_label}${conf} · ${src}`
  }
  if (c.label_status === 'shadow') return t('triage.shadow')
  return t('triage.unlabeled')
}

export function flakeSignal(
  stats: Schemas['FlakeStats'],
  t: TFunction,
): string | null {
  if (stats.is_flaky_candidate) return t('triage.flakeCandidate')
  if (stats.consistently_failing) return t('triage.consistentlyFailing')
  return null
}
