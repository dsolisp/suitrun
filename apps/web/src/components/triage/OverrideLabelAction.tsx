import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { useOverrideClusterLabel } from '@/api/queries'
import { OverrideSelectDialog } from '@/components/triage/OverrideSelectDialog'
import { LABELS, type LabelValue } from '@/components/triage/labels'

type Props = {
  runId: string
  clusterId: string
  initialLabel: Schemas['Label'] | null | undefined
}

export function OverrideLabelAction({ runId, clusterId, initialLabel }: Props) {
  const { t } = useTranslation()
  const mutation = useOverrideClusterLabel(runId)
  const [open, setOpen] = useState(false)
  const [label, setLabel] = useState<LabelValue>('product_bug')
  const [reason, setReason] = useState('')

  return (
    <OverrideSelectDialog
      open={open}
      onOpenChange={setOpen}
      title={t('triage.confirmOverride')}
      triggerLabel={t('triage.override')}
      onOpen={() => {
        setLabel(initialLabel ?? 'product_bug')
        setReason('')
        setOpen(true)
      }}
      selectId="override-label"
      selectLabel={t('triage.label')}
      options={LABELS}
      value={label}
      onValueChange={(v) => setLabel(v as LabelValue)}
      reason={reason}
      onReasonChange={setReason}
      reasonLabel={t('triage.reasonOptional')}
      confirmLabel={t('common.save')}
      confirming={mutation.isPending}
      onConfirm={() =>
        mutation.mutateAsync({
          clusterId,
          body: { label, rationale: reason },
        })
      }
    />
  )
}
