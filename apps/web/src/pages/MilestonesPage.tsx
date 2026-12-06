import { useState, type FormEvent } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useCreateMilestone, useMilestones } from '@/api/queries'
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
import { Textarea } from '@/components/ui/textarea'
import { useProject } from '@/lib/project'

export function MilestonesPage() {
  const { t } = useTranslation()
  const { projectId } = useProject()
  const { data, isLoading } = useMilestones(projectId)
  const createMilestone = useCreateMilestone(projectId)
  const milestones = data?.items ?? []
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [dueDate, setDueDate] = useState('')
  const [description, setDescription] = useState('')
  const [error, setError] = useState<string | null>(null)

  async function onCreate(e: FormEvent) {
    e.preventDefault()
    if (!name.trim()) {
      setError(t('common.nameRequired'))
      return
    }
    try {
      await createMilestone.mutateAsync({
        name: name.trim(),
        description: description.trim() || undefined,
        due_on: dueDate || undefined,
      })
      setName('')
      setDueDate('')
      setDescription('')
      setError(null)
      setOpen(false)
    } catch {
      setError(t('common.nameRequired'))
    }
  }

  return (
    <div className="space-y-4 p-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">{t('milestones.title')}</h1>
        <Button onClick={() => setOpen(true)}>{t('common.create')}</Button>
      </div>

      {isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : milestones.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="grid gap-3 md:grid-cols-2">
          {milestones.map((ms) => (
            <Link
              key={ms.id}
              to="/milestones/$milestoneId"
              params={{ milestoneId: ms.id }}
              className="rounded-lg border border-border bg-bg-elevated p-3 hover:bg-border/20"
            >
              <div className="flex items-start justify-between gap-2">
                <div>
                  <div className="font-medium">{ms.name}</div>
                  <div className="text-xs text-fg-muted">
                    {ms.description || t('common.noDescription')}
                  </div>
                </div>
                <Badge>{ms.is_completed ? 'closed' : 'open'}</Badge>
              </div>
              <div className="mt-3 text-xs text-fg-muted">
                {ms.due_on
                  ? t('milestones.due', { date: ms.due_on })
                  : t('milestones.noDue')}
              </div>
            </Link>
          ))}
        </div>
      )}

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogHeader>
          <DialogTitle>{t('milestones.create')}</DialogTitle>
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
              <Label htmlFor="ms-name">{t('common.name')}</Label>
              <Input
                id="ms-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="ms-due">{t('milestones.dueDate')}</Label>
              <Input
                id="ms-due"
                type="date"
                value={dueDate}
                onChange={(e) => setDueDate(e.target.value)}
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="ms-desc">{t('common.description')}</Label>
              <Textarea
                id="ms-desc"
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
            <Button type="submit" disabled={createMilestone.isPending}>
              {t('common.create')}
            </Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  )
}
