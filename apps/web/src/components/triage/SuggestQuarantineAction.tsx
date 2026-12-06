import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useSuggestQuarantine } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

type Props = {
  runId: string
  clusterId: string
}

export function SuggestQuarantineAction({ runId, clusterId }: Props) {
  const { t } = useTranslation()
  const mutation = useSuggestQuarantine(runId)
  const [open, setOpen] = useState(false)
  const [reason, setReason] = useState('')

  return (
    <>
      <Button
        type="button"
        variant="outline"
        onClick={() => {
          setReason('')
          setOpen(true)
        }}
      >
        {t('triage.suggestQuarantine')}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmQuarantine')}
        note={t('triage.quarantineNote')}
        confirmLabel={t('triage.suggestQuarantine')}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({ clusterId, body: { reason } })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="q-reason">{t('triage.reasonOptional')}</Label>
          <Textarea
            id="q-reason"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </>
  )
}
