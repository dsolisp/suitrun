import { useTranslation } from 'react-i18next'
import { Select } from '@/components/ui/select'
import { useProject } from '@/lib/project'

export function ProjectSwitcher() {
  const { projects, projectId, setProjectId } = useProject()
  const { t } = useTranslation()

  return (
    <div className="flex items-center gap-2 min-w-[200px]">
      <span className="text-xs text-fg-muted shrink-0">{t('common.project')}</span>
      <Select
        value={projectId}
        onChange={(e) => setProjectId(e.target.value)}
        aria-label={t('common.project')}
      >
        {projects.map((p) => (
          <option key={p.id} value={p.id}>
            {p.key} — {p.name}
          </option>
        ))}
      </Select>
    </div>
  )
}
