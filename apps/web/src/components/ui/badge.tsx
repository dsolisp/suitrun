import { cva, type VariantProps } from 'class-variance-authority'
import type { HTMLAttributes } from 'react'
import { cn } from '@/lib/utils'

const badgeVariants = cva(
  'inline-flex items-center rounded px-1.5 h-5 text-[11px] font-medium border',
  {
    variants: {
      variant: {
        default: 'bg-border/40 text-fg border-border',
        accent: 'bg-accent/15 text-accent border-accent/30',
        passed:
          'bg-status-passed/15 text-status-passed border-status-passed/30',
        failed:
          'bg-status-failed/15 text-status-failed border-status-failed/30',
        blocked:
          'bg-status-blocked/15 text-status-blocked border-status-blocked/30',
        retest:
          'bg-status-retest/15 text-status-retest border-status-retest/30',
        untested:
          'bg-status-untested/10 text-status-untested border-status-untested/20',
      },
    },
    defaultVariants: { variant: 'default' },
  },
)

export function Badge({
  className,
  variant,
  ...props
}: HTMLAttributes<HTMLSpanElement> & VariantProps<typeof badgeVariants>) {
  return (
    <span className={cn(badgeVariants({ variant }), className)} {...props} />
  )
}
