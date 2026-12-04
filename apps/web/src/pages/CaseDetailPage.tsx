import { useMemo, useState } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { CaseAttachments } from '@/components/cases/CaseAttachments'
import { CaseStepsList } from '@/components/cases/CaseStepsList'
import { Badge } from '@/components/ui/badge'
import { buttonVariants } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useWorkspace } from '@/lib/useWorkspace'

export function CaseDetailPage() {
  const { t } = useTranslation()
  const { caseId } = useParams({ from: '/_app/cases/$caseId' })
  const data = useWorkspace()
  const testCase = useMemo(
    () => data.cases.find((c) => c.id === caseId) ?? data.cases[0]!,
    [caseId, data.cases],
  )
  const [tab, setTab] = useState('steps')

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
          <div className="mt-1 font-mono text-xs text-accent">{testCase.key}</div>
          <h1 className="text-lg font-semibold">{testCase.title}</h1>
          <div className="mt-2 flex flex-wrap items-center gap-1.5">
            <Badge>{testCase.priority}</Badge>
            <Badge>{testCase.status}</Badge>
            {testCase.tags.map((tag) => (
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

      {testCase.precondition && (
        <div className="space-y-1">
          <div className="text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('caseDetail.precondition')}
          </div>
          <p className="text-sm text-fg-muted">{testCase.precondition}</p>
        </div>
      )}

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="steps">{t('caseEditor.steps')}</TabsTrigger>
          <TabsTrigger value="attachments">
            {t('caseEditor.attachments')}
          </TabsTrigger>
          <TabsTrigger value="versions">{t('caseEditor.versions')}</TabsTrigger>
        </TabsList>

        <TabsContent value="steps" className="mt-3">
          <CaseStepsList steps={testCase.steps} />
        </TabsContent>

        <TabsContent value="attachments" className="mt-3">
          <CaseAttachments attachments={testCase.attachments} />
        </TabsContent>

        <TabsContent value="versions" className="mt-3 space-y-1">
          {testCase.versions.map((version) => (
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
