import { useState, type FormEvent } from 'react'
import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useCreatePlan, usePlans } from '@/api/queries'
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

export function PlansPage() {
  const { t } = useTranslation()
  const { projectId } = useProject()
  const { data, isLoading } = usePlans(projectId)
  const createPlan = useCreatePlan(projectId)
  const plans = data?.items ?? []
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [error, setError] = useState<string | null>(null)

  async function onCreate(e: FormEvent) {
    e.preventDefault()
    if (!name.trim()) {
      setError(t('common.nameRequired'))
      return
    }
    try {
      await createPlan.mutateAsync({
        name: name.trim(),
        description: description.trim() || undefined,
      })
      setName('')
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
        <h1 className="text-lg font-semibold">{t('plans.title')}</h1>
        <Button onClick={() => setOpen(true)}>{t('common.create')}</Button>
      </div>

      {isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : plans.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          {plans.map((plan) => (
            <Link
              key={plan.id}
              to="/plans/$planId"
              params={{ planId: plan.id }}
              className="flex h-10 items-center justify-between border-b border-border px-3 last:border-b-0 hover:bg-border/30"
            >
              <div className="min-w-0">
                <div className="truncate font-medium">{plan.name}</div>
                <div className="truncate text-xs text-fg-muted">
                  {plan.description || t('common.noDescription')}
                </div>
              </div>
              <span className="text-xs text-fg-muted">
                {plan.created_at
                  ? new Date(plan.created_at).toLocaleDateString()
                  : '—'}
              </span>
            </Link>
          ))}
        </div>
      )}

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogHeader>
          <DialogTitle>{t('plans.create')}</DialogTitle>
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
              <Label htmlFor="plan-name">{t('common.name')}</Label>
              <Input
                id="plan-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="plan-desc">{t('common.description')}</Label>
              <Textarea
                id="plan-desc"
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
            <Button type="submit" disabled={createPlan.isPending}>
              {t('common.create')}
            </Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  )
}
