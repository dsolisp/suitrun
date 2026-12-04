import { useMemo, useState } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { workspace } from '@/lib/store'
import { useWorkspace } from '@/lib/useWorkspace'

export function RequirementDetailPage() {
  const { t } = useTranslation()
  const { requirementId } = useParams({
    from: '/_app/requirements/$requirementId',
  })
  const data = useWorkspace()
  const req = data.requirements.find((r) => r.id === requirementId)
  const linked = useMemo(
    () => data.cases.filter((c) => req?.linkedCaseIds.includes(c.id)),
    [data.cases, req],
  )
  const [picking, setPicking] = useState(false)
  const [selected, setSelected] = useState<Set<string>>(new Set())

  if (!req) {
    return (
      <div className="space-y-2 p-4">
        <Link
          to="/requirements"
          className="text-xs text-accent hover:underline"
        >
          ← {t('nav.requirements')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  const coverage = linked.length > 0 ? 100 : 0
  const linkedIds = req.linkedCaseIds
  const candidates = data.cases
    .filter((c) => !linkedIds.includes(c.id))
    .slice(0, 40)

  function toggle(id: string) {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function linkSelected() {
    workspace.linkCasesToRequirement(requirementId, [...selected])
    setSelected(new Set())
    setPicking(false)
  }

  return (
    <div className="mx-auto max-w-3xl space-y-4 p-4">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Link
            to="/requirements"
            className="text-xs text-accent hover:underline"
          >
            ← {t('nav.requirements')}
          </Link>
          <div className="mt-1 font-mono text-xs text-accent">{req.key}</div>
          <h1 className="text-lg font-semibold">{req.title}</h1>
          <div className="mt-1 flex items-center gap-2">
            <Badge>{req.status}</Badge>
            <span className="text-xs text-fg-muted">
              {t('requirements.coverage', { pct: coverage })}
            </span>
          </div>
          <p className="mt-2 text-sm text-fg-muted">
            {req.description || t('common.noDescription')}
          </p>
        </div>
        <Button variant="outline" onClick={() => setPicking((v) => !v)}>
          {t('requirements.linkCases')}
        </Button>
      </div>

      {picking && (
        <div className="space-y-2 rounded-md border border-border p-3">
          <div className="max-h-56 overflow-auto">
            {candidates.map((c) => (
              <label
                key={c.id}
                className="flex h-8 cursor-pointer items-center gap-2 border-b border-border px-1 last:border-b-0"
              >
                <Checkbox
                  checked={selected.has(c.id)}
                  onChange={() => toggle(c.id)}
                />
                <span className="font-mono text-xs text-accent">{c.key}</span>
                <span className="truncate text-sm">{c.title}</span>
              </label>
            ))}
          </div>
          <Button
            size="sm"
            disabled={selected.size === 0}
            onClick={linkSelected}
          >
            {t('requirements.addSelected', { count: selected.size })}
          </Button>
        </div>
      )}

      <div>
        <h2 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
          {t('dashboard.cases')} ({linked.length})
        </h2>
        <div className="overflow-hidden rounded-md border border-border">
          {linked.length === 0 ? (
            <p className="p-3 text-sm text-fg-muted">{t('common.empty')}</p>
          ) : (
            linked.map((c) => (
              <Link
                key={c.id}
                to="/cases/$caseId"
                params={{ caseId: c.id }}
                className="flex h-9 items-center gap-2 border-b border-border px-3 last:border-b-0 hover:bg-border/30"
              >
                <span className="font-mono text-xs text-accent">{c.key}</span>
                <span className="truncate text-sm">{c.title}</span>
              </Link>
            ))
          )}
        </div>
      </div>
    </div>
  )
}
