import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { useOverrideClusterLabel } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'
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
    <>
      <Button
        type="button"
        variant="outline"
        onClick={() => {
          setLabel(initialLabel ?? 'product_bug')
          setReason('')
          setOpen(true)
        }}
      >
        {t('triage.override')}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmOverride')}
        confirmLabel={t('common.save')}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({
            clusterId,
            body: { label, rationale: reason },
          })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="override-label">{t('triage.label')}</Label>
          <select
            id="override-label"
            className="h-8 w-full rounded-md border border-border bg-bg px-2 text-sm"
            value={label}
            onChange={(e) => setLabel(e.target.value as LabelValue)}
          >
            {LABELS.map((l) => (
              <option key={l} value={l}>
                {l}
              </option>
            ))}
          </select>
        </div>
        <div className="space-y-1">
          <Label htmlFor="override-reason">{t('triage.reasonOptional')}</Label>
          <Textarea
            id="override-reason"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </>
  )
}
