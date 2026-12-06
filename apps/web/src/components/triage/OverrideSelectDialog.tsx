import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

type Props = {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  triggerLabel: string
  onOpen: () => void
  selectId: string
  selectLabel: string
  options: readonly string[]
  value: string
  onValueChange: (value: string) => void
  reason: string
  onReasonChange: (reason: string) => void
  reasonLabel: string
  confirmLabel: string
  confirming: boolean
  onConfirm: () => Promise<unknown>
}

export function OverrideSelectDialog({
  open,
  onOpenChange,
  title,
  triggerLabel,
  onOpen,
  selectId,
  selectLabel,
  options,
  value,
  onValueChange,
  reason,
  onReasonChange,
  reasonLabel,
  confirmLabel,
  confirming,
  onConfirm,
}: Props) {
  return (
    <>
      <Button type="button" variant="outline" onClick={onOpen}>
        {triggerLabel}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={onOpenChange}
        title={title}
        confirmLabel={confirmLabel}
        confirming={confirming}
        onConfirm={onConfirm}
      >
        <div className="space-y-1">
          <Label htmlFor={selectId}>{selectLabel}</Label>
          <Select
            id={selectId}
            value={value}
            onChange={(e) => onValueChange(e.target.value)}
          >
            {options.map((o) => (
              <option key={o} value={o}>
                {o}
              </option>
            ))}
          </Select>
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${selectId}-reason`}>{reasonLabel}</Label>
          <Textarea
            id={`${selectId}-reason`}
            value={reason}
            onChange={(e) => onReasonChange(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </>
  )
}
