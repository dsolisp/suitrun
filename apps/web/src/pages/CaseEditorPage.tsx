import { useEffect, useState } from 'react'
import { Link, useNavigate, useParams } from '@tanstack/react-router'
import { ArrowDown, ArrowUp, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/client'
import { useCase, useUpdateCase } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'

type EditorStep = {
  key: string
  action: string
  expected: string
}

function emptyStep(): EditorStep {
  return { key: `s-${Date.now()}-${Math.random()}`, action: '', expected: '' }
}

export function CaseEditorPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { caseId } = useParams({ from: '/_app/cases/$caseId/edit' })
  const caseQuery = useCase(caseId)
  const update = useUpdateCase(caseId)
  const initial = caseQuery.data

  const [title, setTitle] = useState('')
  const [precondition, setPrecondition] = useState('')
  const [priority, setPriority] = useState('medium')
  const [steps, setSteps] = useState<EditorStep[]>([])
  const [tab, setTab] = useState('steps')
  const [error, setError] = useState<string | null>(null)
  const [savedAt, setSavedAt] = useState<string | null>(null)
  const [hydrated, setHydrated] = useState(false)

  useEffect(() => {
    if (!initial || hydrated) return
    setTitle(initial.title)
    setPrecondition(initial.preconditions ?? '')
    setPriority(initial.priority || 'medium')
    setSteps(
      (initial.steps ?? []).map((s) => ({
        key: s.id ?? `s-${s.position}`,
        action: s.action,
        expected: s.expected,
      })),
    )
    setHydrated(true)
  }, [initial, hydrated])

  function updateStep(index: number, patch: Partial<EditorStep>) {
    setSteps((prev) => {
      const next = [...prev]
      next[index] = { ...next[index]!, ...patch }
      return next
    })
  }

  function moveStep(index: number, delta: number) {
    setSteps((prev) => {
      const target = index + delta
      if (target < 0 || target >= prev.length) return prev
      const next = [...prev]
      const tmp = next[index]!
      next[index] = next[target]!
      next[target] = tmp
      return next
    })
  }

  function removeStep(index: number) {
    setSteps((prev) => prev.filter((_, i) => i !== index))
  }

  async function onSave() {
    setError(null)
    if (!title.trim()) {
      setError(t('caseEditor.titleRequired'))
      return
    }
    if (steps.length === 0) {
      setError(t('caseEditor.stepsRequired'))
      return
    }
    const blank = steps.findIndex(
      (s) => !s.action.trim() || !s.expected.trim(),
    )
    if (blank >= 0) {
      setError(t('caseEditor.stepFieldsRequired', { n: blank + 1 }))
      return
    }

    try {
      await update.mutateAsync({
        patch: {
          title: title.trim(),
          priority,
        },
        version: {
          preconditions: precondition.trim() || undefined,
          steps: steps.map((s) => ({
            action: s.action.trim(),
            expected: s.expected.trim(),
          })),
        },
      })
      setSavedAt(new Date().toLocaleTimeString())
      void navigate({
        to: '/cases/$caseId',
        params: { caseId },
      })
    } catch (err) {
      if (err instanceof ApiError) {
        setError(t('caseEditor.saveFailed'))
        return
      }
      setError(t('caseEditor.saveFailed'))
    }
  }

  if (caseQuery.isLoading || !hydrated) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

  if (!initial) {
    return (
      <div className="space-y-2 p-4">
        <Link to="/repository" className="text-xs text-accent hover:underline">
          ← {t('nav.repository')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  return (
    <div className="mx-auto max-w-4xl space-y-4 p-4">
      <div className="flex items-center justify-between gap-3">
        <div>
          <Link
            to="/cases/$caseId"
            params={{ caseId: initial.id }}
            className="text-xs text-accent hover:underline"
          >
            ← {initial.external_key}
          </Link>
          <h1 className="text-lg font-semibold">{t('caseEditor.title')}</h1>
          <div className="font-mono text-xs text-fg-muted">
            {initial.external_key}
          </div>
        </div>
        <div className="flex items-center gap-2">
          {savedAt && (
            <span className="text-xs text-fg-muted">
              {t('caseEditor.savedAt', { time: savedAt })}
            </span>
          )}
          <Button disabled={update.isPending} onClick={() => void onSave()}>
            {update.isPending ? t('common.loading') : t('common.save')}
          </Button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="rounded-md border border-status-failed/40 bg-status-failed/10 px-3 py-2 text-sm text-status-failed"
        >
          {error}
        </div>
      )}

      <div className="grid gap-3 sm:grid-cols-[1fr_140px]">
        <div className="space-y-1">
          <Label htmlFor="title">Title</Label>
          <Input
            id="title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            required
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="priority">Priority</Label>
          <Select
            id="priority"
            value={priority}
            onChange={(e) => setPriority(e.target.value)}
          >
            {['P0', 'P1', 'P2', 'P3', 'medium', 'high', 'low'].map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </Select>
        </div>
      </div>

      <div className="space-y-1">
        <Label htmlFor="pre">{t('caseDetail.precondition')}</Label>
        <Textarea
          id="pre"
          value={precondition}
          onChange={(e) => setPrecondition(e.target.value)}
        />
      </div>

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="steps">{t('caseEditor.steps')}</TabsTrigger>
        </TabsList>

        <TabsContent value="steps" className="mt-3 space-y-2">
          {steps.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('caseEditor.noSteps')}</p>
          ) : (
            steps.map((step, index) => (
              <div
                key={step.key}
                className="grid gap-2 rounded-md border border-border p-3 sm:grid-cols-[40px_1fr_1fr_auto]"
              >
                <div className="pt-2 font-mono text-xs text-fg-muted">
                  {index + 1}
                </div>
                <div className="space-y-1">
                  <Label className="sm:sr-only">{t('caseEditor.action')}</Label>
                  <Input
                    value={step.action}
                    onChange={(e) =>
                      updateStep(index, { action: e.target.value })
                    }
                  />
                </div>
                <div className="space-y-1">
                  <Label className="sm:sr-only">
                    {t('caseEditor.expected')}
                  </Label>
                  <Textarea
                    value={step.expected}
                    onChange={(e) =>
                      updateStep(index, { expected: e.target.value })
                    }
                  />
                </div>
                <div className="flex flex-col gap-1">
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t('caseEditor.moveUp')}
                    disabled={index === 0}
                    onClick={() => moveStep(index, -1)}
                  >
                    <ArrowUp className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t('caseEditor.moveDown')}
                    disabled={index === steps.length - 1}
                    onClick={() => moveStep(index, 1)}
                  >
                    <ArrowDown className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t('common.delete')}
                    onClick={() => removeStep(index)}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                </div>
              </div>
            ))
          )}
          <Button
            variant="outline"
            onClick={() => setSteps((prev) => [...prev, emptyStep()])}
          >
            {t('caseEditor.addStep')}
          </Button>
        </TabsContent>
      </Tabs>
    </div>
  )
}
