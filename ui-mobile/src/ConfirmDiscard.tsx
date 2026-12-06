import { Button } from '@/components/ui/button'

export function ConfirmDiscard({
  title,
  description,
  onKeep,
  onDiscard,
}: {
  title: string
  description: string
  onKeep: () => void
  onDiscard: () => void
}) {
  return (
    <div
      className="py-6"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="discard-title"
      aria-describedby="discard-description"
    >
      <h2 id="discard-title" className="font-heading text-lg font-semibold">
        {title}
      </h2>
      <p id="discard-description" className="mt-1.5 text-sm leading-relaxed text-muted-foreground">
        {description}
      </p>
      <div className="mt-5 grid grid-cols-2 gap-2">
        <Button variant="outline" size="lg" autoFocus onClick={onKeep}>
          继续编辑
        </Button>
        <Button variant="destructive" size="lg" onClick={onDiscard}>
          放弃并关闭
        </Button>
      </div>
    </div>
  )
}
