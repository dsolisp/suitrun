import { useState, type FormEvent } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import type { Requirement } from '@/api/types'
import { Badge } from '@/components/ui/badge'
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
import { Select } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { workspace } from '@/lib/store'
import { useWorkspace } from '@/lib/useWorkspace'

export function RequirementsPage() {
  const { t } = useTranslation()
  const { requirements } = useWorkspace()
  const [open, setOpen] = useState(false)
  const [key, setKey] = useState('')
  const [title, setTitle] = useState('')
  const [description, setDescription] = useState('')
  const [status, setStatus] = useState<Requirement['status']>('draft')
  const [error, setError] = useState<string | null>(null)

  function onCreate(e: FormEvent) {
    e.preventDefault()
    if (!key.trim() || !title.trim()) {
      setError(t('requirements.fieldsRequired'))
      return
    }
    workspace.upsertRequirement({
      id: `req-${Date.now()}`,
      projectId: 'p-1',
      key: key.trim(),
      title: title.trim(),
      description: description.trim(),
      status,
      linkedCaseIds: [],
    })
    setKey('')
    setTitle('')
    setDescription('')
    setStatus('draft')
    setError(null)
    setOpen(false)
  }

  return (
    <div className="space-y-4 p-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">{t('requirements.title')}</h1>
        <Button onClick={() => setOpen(true)}>{t('common.create')}</Button>
      </div>

      {requirements.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          <div className="grid h-8 grid-cols-[100px_minmax(0,1fr)_100px_80px] items-center border-b border-border bg-bg px-3 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            <span>Key</span>
            <span>Title</span>
            <span>Status</span>
            <span>Links</span>
          </div>
          {requirements.map((req) => (
            <Link
              key={req.id}
              to="/requirements/$requirementId"
              params={{ requirementId: req.id }}
              className="grid h-10 grid-cols-[100px_minmax(0,1fr)_100px_80px] items-center border-b border-border px-3 last:border-b-0 hover:bg-border/30"
            >
              <span className="font-mono text-xs text-accent">{req.key}</span>
              <div className="min-w-0 truncate text-sm">{req.title}</div>
              <Badge>{req.status}</Badge>
              <span className="text-xs text-fg-muted">
                {req.linkedCaseIds.length}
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
        <form onSubmit={onCreate}>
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
              <Label htmlFor="req-status">Status</Label>
              <Select
                id="req-status"
                value={status}
                onChange={(e) =>
                  setStatus(e.target.value as Requirement['status'])
                }
              >
                {(['draft', 'approved', 'obsolete'] as const).map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </Select>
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
            <Button type="submit">{t('common.create')}</Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  )
}
