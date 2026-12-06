import { useState } from 'react'
import { Link, useNavigate } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/client'
import {
  useCases,
  useCreateRun,
  useMilestones,
  usePlans,
} from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { useProject } from '@/lib/project'

export function CreateRunPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { projectId } = useProject()
  const casesQuery = useCases(projectId)
  const plansQuery = usePlans(projectId)
  const milestonesQuery = useMilestones(projectId)
  const createRun = useCreateRun(projectId)

  const [step, setStep] = useState(1)
  const [name, setName] = useState('')
  const [planId, setPlanId] = useState('')
  const [milestoneId, setMilestoneId] = useState('')
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [error, setError] = useState<string | null>(null)

  const cases = casesQuery.data?.items ?? []
  const plans = plansQuery.data?.items ?? []
  const milestones = milestonesQuery.data?.items ?? []

  function toggle(id: string) {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function selectAll() {
    setSelected(new Set(cases.map((c) => c.id)))
  }

  async function createAndGo() {
    setError(null)
    if (!name.trim()) {
      setError(t('runs.nameRequired'))
      return
    }
    if (selected.size === 0) {
      setError(t('runs.casesRequired'))
      return
    }
    try {
      const run = await createRun.mutateAsync({
        name: name.trim(),
        plan_id: planId || undefined,
        milestone_id: milestoneId || undefined,
        case_ids: [...selected],
      })
      void navigate({
        to: '/runs/$runId',
        params: { runId: run.id },
        search: { status: undefined },
      })
    } catch (err) {
      if (!(err instanceof ApiError)) {
        setError(t('runs.createFailed'))
        return
      }
      setError(t('runs.createFailed'))
    }
  }

  return (
    <div className="mx-auto max-w-2xl space-y-4 p-4">
      <div>
        <Link to="/runs" className="text-xs text-accent hover:underline">
          ← {t('nav.runs')}
        </Link>
        <h1 className="text-lg font-semibold">{t('runs.wizardTitle')}</h1>
        <p className="text-xs text-fg-muted">
          {t('runs.stepOf', { step, total: 3 })}
        </p>
      </div>

      {error && (
        <div
          role="alert"
          className="rounded-md border border-status-failed/40 bg-status-failed/10 px-3 py-2 text-sm text-status-failed"
        >
          {error}
        </div>
      )}

      {step === 1 && (
        <div className="space-y-3 rounded-lg border border-border bg-bg-elevated p-4">
          <div className="space-y-1">
            <Label htmlFor="run-name">{t('runs.runName')}</Label>
            <Input
              id="run-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="Sprint regression"
              required
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="plan">{t('runs.sourcePlan')}</Label>
            <Select
              id="plan"
              value={planId}
              onChange={(e) => setPlanId(e.target.value)}
            >
              <option value="">{t('runs.manualSelect')}</option>
              {plans.map((plan) => (
                <option key={plan.id} value={plan.id}>
                  {plan.name}
                </option>
              ))}
            </Select>
          </div>
          <div className="space-y-1">
            <Label htmlFor="ms">{t('runs.milestoneOptional')}</Label>
            <Select
              id="ms"
              value={milestoneId}
              onChange={(e) => setMilestoneId(e.target.value)}
            >
              <option value="">{t('common.none')}</option>
              {milestones.map((ms) => (
                <option key={ms.id} value={ms.id}>
                  {ms.name}
                </option>
              ))}
            </Select>
          </div>
          <div className="flex justify-end">
            <Button disabled={!name.trim()} onClick={() => setStep(2)}>
              {t('common.next')}
            </Button>
          </div>
        </div>
      )}

      {step === 2 && (
        <div className="space-y-3 rounded-lg border border-border bg-bg-elevated p-4">
          <div className="flex items-center justify-between">
            <Label>{t('runs.selectCases')}</Label>
            <Button variant="ghost" size="sm" onClick={selectAll}>
              {t('runs.selectAll', { count: cases.length })}
            </Button>
          </div>
          <div className="max-h-80 overflow-auto rounded-md border border-border">
            {cases.length === 0 ? (
              <p className="p-3 text-sm text-fg-muted">{t('common.empty')}</p>
            ) : (
              cases.map((c) => (
                <label
                  key={c.id}
                  className="flex h-8 cursor-pointer items-center gap-2 border-b border-border px-2 last:border-b-0 hover:bg-border/30"
                >
                  <Checkbox
                    checked={selected.has(c.id)}
                    onChange={() => toggle(c.id)}
                  />
                  <span className="font-mono text-xs text-accent">
                    {c.external_key}
                  </span>
                  <span className="truncate">{c.title}</span>
                </label>
              ))
            )}
          </div>
          <div className="flex justify-between">
            <Button variant="outline" onClick={() => setStep(1)}>
              {t('common.back')}
            </Button>
            <Button
              disabled={selected.size === 0}
              onClick={() => setStep(3)}
            >
              {t('common.next')}
            </Button>
          </div>
        </div>
      )}

      {step === 3 && (
        <div className="space-y-3 rounded-lg border border-border bg-bg-elevated p-4">
          <h2 className="text-sm font-semibold">{t('runs.review')}</h2>
          <dl className="space-y-2 text-[13px]">
            <div className="flex justify-between gap-4">
              <dt className="text-fg-muted">{t('runs.runName')}</dt>
              <dd>{name}</dd>
            </div>
            <div className="flex justify-between gap-4">
              <dt className="text-fg-muted">{t('nav.plans')}</dt>
              <dd>
                {plans.find((p) => p.id === planId)?.name ??
                  t('runs.manualSelect')}
              </dd>
            </div>
            <div className="flex justify-between gap-4">
              <dt className="text-fg-muted">{t('nav.milestones')}</dt>
              <dd>
                {milestones.find((m) => m.id === milestoneId)?.name ?? '—'}
              </dd>
            </div>
            <div className="flex justify-between gap-4">
              <dt className="text-fg-muted">{t('dashboard.cases')}</dt>
              <dd>{selected.size}</dd>
            </div>
          </dl>
          <div className="flex justify-between">
            <Button variant="outline" onClick={() => setStep(2)}>
              {t('common.back')}
            </Button>
            <Button
              disabled={createRun.isPending}
              onClick={() => void createAndGo()}
            >
              {createRun.isPending ? t('common.loading') : t('common.create')}
            </Button>
          </div>
        </div>
      )}
    </div>
  )
}
