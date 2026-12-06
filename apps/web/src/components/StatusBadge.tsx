import { useTranslation } from 'react-i18next'
import { asExecutionStatus, type ExecutionStatus } from '@/api/types'
import { Badge } from '@/components/ui/badge'

const variantMap: Record<
  ExecutionStatus,
  'passed' | 'failed' | 'blocked' | 'retest' | 'untested'
> = {
  passed: 'passed',
  failed: 'failed',
  blocked: 'blocked',
  retest: 'retest',
  untested: 'untested',
}

export function StatusBadge({ status }: { status: string }) {
  const { t } = useTranslation()
  const normalized = asExecutionStatus(status)
  return (
    <Badge variant={variantMap[normalized]}>{t(`status.${normalized}`)}</Badge>
  )
}
