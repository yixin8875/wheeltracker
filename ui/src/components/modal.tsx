import { useRef, type ReactNode } from 'react';
import { cn } from '@/lib/utils';
import { useDialogFocus } from '@/lib/use-dialog-focus';

/** Shared desktop modal shell: backdrop, dialog semantics, focus trap,
 * Escape to cancel, and focus return to the trigger. */
export function Modal({
  labelledBy,
  onClose,
  className,
  children,
}: {
  labelledBy: string;
  onClose: () => void;
  className?: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLElement>(null);
  useDialogFocus(ref, onClose);
  return (
    <div className="modal-backdrop fixed inset-0 z-50 grid place-items-center overflow-y-auto bg-black/40 p-4 backdrop-blur-sm">
      <section
        ref={ref}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        className={cn(
          'modal w-full space-y-3 rounded-lg border bg-card p-5 shadow-xl outline-none',
          className,
        )}
      >
        {children}
      </section>
    </div>
  );
}
