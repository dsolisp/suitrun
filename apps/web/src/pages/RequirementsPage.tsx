import { useState, type FormEvent } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useCreateRequirement, useRequirements } from '@/api/queries'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogBody,
  DialogClose,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { useProject } from '@/lib/project'

export function RequirementsPage() {
  const { t } = useTranslation()
  const { projectId } = useProject()
  const { data, isLoading } = useRequirements(projectId)
  const createRequirement = useCreateRequirement(projectId)
  const requirements = data?.items ?? []
  const [open, setOpen] = useState(false)
  const [key, setKey] = useState('')
  const [title, setTitle] = useState('')
  const [description, setDescription] = useState('')
  const [error, setError] = useState<string | null>(null)

  async function onCreate(e: FormEvent) {
    e.preventDefault()
    if (!key.trim() || !title.trim()) {
      setError(t('requirements.fieldsRequired'))
      return
    }
    try {
      await createRequirement.mutateAsync({
        external_key: key.trim(),
        title: title.trim(),
        description: description.trim() || undefined,
      })
      setKey('')
      setTitle('')
      setDescription('')
      setError(null)
      setOpen(false)
    } catch {
      setError(t('requirements.fieldsRequired'))
    }
  }

  return (
    <div className="space-y-4 p-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">{t('requirements.title')}</h1>
        <Button onClick={() => setOpen(true)}>{t('common.create')}</Button>
      </div>

      {isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : requirements.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          <div className="grid h-8 grid-cols-[100px_minmax(0,1fr)_80px] items-center border-b border-border bg-bg px-3 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            <span>Key</span>
            <span>Title</span>
            <span>Links</span>
          </div>
          {requirements.map((req) => (
            <Link
              key={req.id}
              to="/requirements/$requirementId"
              params={{ requirementId: req.id }}
              className="grid h-10 grid-cols-[100px_minmax(0,1fr)_80px] items-center border-b border-border px-3 last:border-b-0 hover:bg-border/30"
            >
              <span className="font-mono text-xs text-accent">
                {req.external_key}
              </span>
              <div className="min-w-0 truncate text-sm">{req.title}</div>
              <span className="text-xs text-fg-muted">
                {(req.case_ids ?? []).length}
              </span>
            </Link>
          ))}
        </div>
      )}

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogHeader>
          <DialogTitle>{t('requirements.create')}</DialogTitle>
          <DialogClose onClose={() => setOpen(false)} />
        </DialogHeader>
        <form onSubmit={(e) => void onCreate(e)}>
          <DialogBody className="space-y-3">
            {error && (
              <p role="alert" className="text-sm text-status-failed">
                {error}
              </p>
            )}
            <div className="space-y-1">
              <Label htmlFor="req-key">Key</Label>
              <Input
                id="req-key"
                value={key}
                onChange={(e) => setKey(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="req-title">Title</Label>
              <Input
                id="req-title"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="req-desc">{t('common.description')}</Label>
              <Textarea
                id="req-desc"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
              />
            </div>
          </DialogBody>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => setOpen(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={createRequirement.isPending}>
              {t('common.create')}
            </Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  )
}
