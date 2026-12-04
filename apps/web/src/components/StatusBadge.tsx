import { useTranslation } from 'react-i18next'
import type { ExecutionStatus } from '@/api/types'
import { Badge } from '@/components/ui/badge'

const variantMap = {
  passed: 'passed',
  failed: 'failed',
  blocked: 'blocked',
  retest: 'retest',
  untested: 'untested',
} as const

export function StatusBadge({ status }: { status: ExecutionStatus }) {
  const { t } = useTranslation()
  return <Badge variant={variantMap[status]}>{t(`status.${status}`)}</Badge>
}
