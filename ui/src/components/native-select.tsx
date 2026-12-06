import type { ComponentProps } from 'react';
import { ChevronsUpDownIcon } from 'lucide-react';
import { cn } from '@/lib/utils';

/**
 * Native <select> styled to match the coss select trigger.
 * Kept native so desktop keyboard/IME behaviour and `selectOption` automation
 * stay predictable inside the Tauri webview.
 */
export function NativeSelect({
  className,
  selectClassName,
  children,
  ...props
}: ComponentProps<'select'> & { selectClassName?: string }) {
  return (
    <span className={cn('relative inline-flex w-full min-w-0 items-center', className)}>
      <select
        className={cn(
          'h-8.5 w-full min-w-0 appearance-none rounded-lg border border-input bg-background px-[calc(--spacing(3)-1px)] pe-8 text-sm text-foreground shadow-xs/5 outline-none transition-shadow focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-64 sm:h-7.5',
          selectClassName,
        )}
        {...props}
      >
        {children}
      </select>
      <ChevronsUpDownIcon className="pointer-events-none absolute end-2.5 size-4 opacity-70" />
    </span>
  );
}
