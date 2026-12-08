import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useSuggestQuarantine } from '@/api/queries'
import { useAuth } from '@/lib/auth'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

type Props = {
  runId: string
  clusterId: string
}

function defaultExpiryIso(): string {
  const d = new Date()
  d.setUTCDate(d.getUTCDate() + 14)
  return d.toISOString().slice(0, 10)
}

export function SuggestQuarantineAction({ runId, clusterId }: Props) {
  const { t } = useTranslation()
  const { user } = useAuth()
  const mutation = useSuggestQuarantine(runId)
  const [open, setOpen] = useState(false)
  const [reason, setReason] = useState('')
  const [expiresOn, setExpiresOn] = useState(defaultExpiryIso)

  return (
    <>
      <Button
        type="button"
        variant="outline"
        onClick={() => {
          setReason('')
          setExpiresOn(defaultExpiryIso())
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
        disabled={!user || !expiresOn}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({
            clusterId,
            body: {
              reason,
              owner_id: user!.id,
              expires_at: new Date(`${expiresOn}T23:59:59.000Z`).toISOString(),
            },
          })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="q-expires">{t('triage.quarantineExpires')}</Label>
          <Input
            id="q-expires"
            type="date"
            value={expiresOn}
            onChange={(e) => setExpiresOn(e.target.value)}
          />
        </div>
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
