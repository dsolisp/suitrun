import { useState } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useCase, useCaseVersions } from '@/api/queries'
import { CaseStepsList } from '@/components/cases/CaseStepsList'
import { Badge } from '@/components/ui/badge'
import { buttonVariants } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'

export function CaseDetailPage() {
  const { t } = useTranslation()
  const { caseId } = useParams({ from: '/_app/cases/$caseId' })
  const caseQuery = useCase(caseId)
  const versionsQuery = useCaseVersions(caseId)
  const testCase = caseQuery.data
  const [tab, setTab] = useState('steps')

  if (caseQuery.isLoading) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

  if (!testCase) {
    return (
      <div className="space-y-2 p-4">
        <Link to="/repository" className="text-xs text-accent hover:underline">
          ← {t('nav.repository')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  const steps = (testCase.steps ?? []).map((s, i) => ({
    id: s.id,
    position: s.position ?? i + 1,
    action: s.action,
    expected: s.expected,
  }))

  return (
    <div className="mx-auto max-w-4xl space-y-4 p-4">
      <div className="flex items-start justify-between gap-3">
        <div>
          <Link
            to="/repository"
            className="text-xs text-accent hover:underline"
          >
            ← {t('nav.repository')}
          </Link>
          <div className="mt-1 font-mono text-xs text-accent">
            {testCase.external_key}
          </div>
          <h1 className="text-lg font-semibold">{testCase.title}</h1>
          <div className="mt-2 flex flex-wrap items-center gap-1.5">
            <Badge>{testCase.priority}</Badge>
            <Badge>{testCase.case_type}</Badge>
            {(testCase.tags ?? []).map((tag) => (
              <Badge key={tag}>{tag}</Badge>
            ))}
          </div>
        </div>
        <Link
          to="/cases/$caseId/edit"
          params={{ caseId: testCase.id }}
          className={buttonVariants()}
        >
          {t('common.edit')}
        </Link>
      </div>

      {testCase.preconditions && (
        <div className="space-y-1">
          <div className="text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('caseDetail.precondition')}
          </div>
          <p className="text-sm text-fg-muted">{testCase.preconditions}</p>
        </div>
      )}

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="steps">{t('caseEditor.steps')}</TabsTrigger>
          <TabsTrigger value="versions">{t('caseEditor.versions')}</TabsTrigger>
        </TabsList>

        <TabsContent value="steps" className="mt-3">
          <CaseStepsList steps={steps} />
        </TabsContent>

        <TabsContent value="versions" className="mt-3 space-y-1">
          {(versionsQuery.data?.items ?? []).map((version) => (
            <div
              key={version.id}
              className="rounded-md border border-border px-3 py-2"
            >
              <div className="flex items-center justify-between">
                <span className="font-medium">v{version.version}</span>
                <span className="text-xs text-fg-muted">
                  {new Date(version.created_at).toLocaleString()}
                </span>
              </div>
              <div className="text-xs text-fg-muted">{version.summary}</div>
            </div>
          ))}
          {!versionsQuery.isLoading &&
            (versionsQuery.data?.items.length ?? 0) === 0 && (
              <p className="text-sm text-fg-muted">{t('common.empty')}</p>
            )}
        </TabsContent>
      </Tabs>
    </div>
  )
}
