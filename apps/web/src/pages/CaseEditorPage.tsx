import { useMemo, useState } from 'react'
import { Link, useNavigate, useParams } from '@tanstack/react-router'
import { ArrowDown, ArrowUp, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { api, ApiError } from '@/api/client'
import type { Attachment, TestStep } from '@/api/types'
import { CaseAttachments } from '@/components/cases/CaseAttachments'
import { StepFieldImages } from '@/components/cases/StepFieldImages'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { workspace } from '@/lib/store'
import { useWorkspace } from '@/lib/useWorkspace'

function emptyStep(index: number): TestStep {
  return {
    id: `s-new-${index}-${Date.now()}`,
    index,
    action: '',
    expected: '',
    actionAttachments: [],
    expectedAttachments: [],
  }
}

export function CaseEditorPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { caseId } = useParams({ from: '/_app/cases/$caseId/edit' })
  const data = useWorkspace()
  const initial = useMemo(
    () => data.cases.find((c) => c.id === caseId) ?? data.cases[0]!,
    [caseId, data.cases],
  )
  const [title, setTitle] = useState(initial.title)
  const [precondition, setPrecondition] = useState(initial.precondition ?? '')
  const [priority, setPriority] = useState(initial.priority)
  const [steps, setSteps] = useState<TestStep[]>(() =>
    initial.steps.map((step) => ({
      ...step,
      actionAttachments: [...step.actionAttachments],
      expectedAttachments: [...step.expectedAttachments],
    })),
  )
  const [tab, setTab] = useState('steps')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [savedAt, setSavedAt] = useState<string | null>(null)

  function updateStep(index: number, patch: Partial<TestStep>) {
    setSteps((prev) => {
      const next = [...prev]
      next[index] = { ...next[index]!, ...patch }
      return next
    })
  }

  function addAttachment(
    index: number,
    field: 'actionAttachments' | 'expectedAttachments',
    file: Attachment,
  ) {
    setSteps((prev) => {
      const next = [...prev]
      const step = next[index]!
      next[index] = { ...step, [field]: [...step[field], file] }
      return next
    })
  }

  function removeAttachment(
    index: number,
    field: 'actionAttachments' | 'expectedAttachments',
    attachmentId: string,
  ) {
    setSteps((prev) => {
      const next = [...prev]
      const step = next[index]!
      next[index] = {
        ...step,
        [field]: step[field].filter((a) => a.id !== attachmentId),
      }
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
      return next.map((step, i) => ({ ...step, index: i + 1 }))
    })
  }

  function removeStep(index: number) {
    setSteps((prev) =>
      prev
        .filter((_, i) => i !== index)
        .map((step, i) => ({ ...step, index: i + 1 })),
    )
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

    setSaving(true)
    const payload = {
      title: title.trim(),
      precondition: precondition.trim(),
      priority,
      steps,
    }

    try {
      try {
        await api.updateCase(initial.id, {
          title: payload.title,
          priority: payload.priority,
        })
      } catch (err) {
        if (!(err instanceof ApiError)) throw err
      }
      workspace.updateCase(initial.id, payload)
      setSavedAt(new Date().toLocaleTimeString())
      void navigate({
        to: '/cases/$caseId',
        params: { caseId: initial.id },
      })
    } catch {
      setError(t('caseEditor.saveFailed'))
    } finally {
      setSaving(false)
    }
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
            ← {initial.key}
          </Link>
          <h1 className="text-lg font-semibold">{t('caseEditor.title')}</h1>
          <div className="font-mono text-xs text-fg-muted">{initial.key}</div>
        </div>
        <div className="flex items-center gap-2">
          {savedAt && (
            <span className="text-xs text-fg-muted">
              {t('caseEditor.savedAt', { time: savedAt })}
            </span>
          )}
          <Button disabled={saving} onClick={() => void onSave()}>
            {saving ? t('common.loading') : t('common.save')}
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
            onChange={(e) =>
              setPriority(e.target.value as typeof priority)
            }
          >
            {['P0', 'P1', 'P2', 'P3'].map((p) => (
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
          <TabsTrigger value="attachments">
            {t('caseEditor.attachments')}
          </TabsTrigger>
          <TabsTrigger value="versions">{t('caseEditor.versions')}</TabsTrigger>
        </TabsList>

        <TabsContent value="steps" className="mt-3 space-y-2">
          {steps.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('caseEditor.noSteps')}</p>
          ) : (
            steps.map((step, index) => (
              <div
                key={step.id}
                className="grid gap-2 rounded-md border border-border p-3 sm:grid-cols-[40px_1fr_1fr_auto]"
              >
                <div className="pt-2 font-mono text-xs text-fg-muted">
                  {index + 1}
                </div>
                <div className="space-y-1">
                  <Label className="sm:sr-only">
                    {t('caseEditor.action')}
                  </Label>
                  <Input
                    value={step.action}
                    onChange={(e) =>
                      updateStep(index, { action: e.target.value })
                    }
                  />
                  <StepFieldImages
                    attachments={step.actionAttachments}
                    editable
                    onAdd={(file) =>
                      addAttachment(index, 'actionAttachments', file)
                    }
                    onRemove={(id) =>
                      removeAttachment(index, 'actionAttachments', id)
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
                  <StepFieldImages
                    attachments={step.expectedAttachments}
                    editable
                    onAdd={(file) =>
                      addAttachment(index, 'expectedAttachments', file)
                    }
                    onRemove={(id) =>
                      removeAttachment(index, 'expectedAttachments', id)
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
            onClick={() =>
              setSteps((prev) => [...prev, emptyStep(prev.length + 1)])
            }
          >
            {t('caseEditor.addStep')}
          </Button>
        </TabsContent>

        <TabsContent value="attachments" className="mt-3">
          <CaseAttachments attachments={initial.attachments} />
        </TabsContent>

        <TabsContent value="versions" className="mt-3 space-y-1">
          {initial.versions.map((version) => (
            <div
              key={version.id}
              className="rounded-md border border-border px-3 py-2"
            >
              <div className="flex items-center justify-between">
                <span className="font-medium">v{version.version}</span>
                <span className="text-xs text-fg-muted">
                  {new Date(version.createdAt).toLocaleString()}
                </span>
              </div>
              <div className="text-xs text-fg-muted">
                {version.createdBy} · {version.summary}
              </div>
            </div>
          ))}
        </TabsContent>
      </Tabs>
    </div>
  )
}
