import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useCreateClusterDefect } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

type Props = {
  runId: string
  clusterId: string
  disabled?: boolean
}

export function CreateDefectAction({ runId, clusterId, disabled }: Props) {
  const { t } = useTranslation()
  const mutation = useCreateClusterDefect(runId)
  const [open, setOpen] = useState(false)
  const [url, setUrl] = useState('')
  const [title, setTitle] = useState('')

  return (
    <>
      <Button
        type="button"
        variant="outline"
        disabled={disabled}
        onClick={() => {
          setUrl('')
          setTitle('')
          setOpen(true)
        }}
      >
        {t('triage.createDefect')}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmDefect')}
        confirmLabel={t('triage.createDefect')}
        disabled={!url.trim()}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({
            clusterId,
            body: { url: url.trim(), title: title.trim() },
          })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="defect-url">{t('triage.defectUrl')}</Label>
          <Input
            id="defect-url"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="defect-title">{t('common.name')}</Label>
          <Input
            id="defect-title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </>
  )
}
