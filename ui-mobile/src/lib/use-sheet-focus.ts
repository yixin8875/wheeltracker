import { useEffect, useRef, type RefObject } from 'react'

const FOCUSABLE = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled]):not([type="hidden"])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(',')

function focusable(container: HTMLElement) {
  return [...container.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (element) => element.getClientRects().length > 0,
  )
}

/** Keeps keyboard focus inside a bottom sheet, locks the page behind it, and
 * returns focus to the control that opened the sheet when it closes. */
export function useSheetFocus(ref: RefObject<HTMLElement>, onClose: () => void) {
  const closeRef = useRef(onClose)

  useEffect(() => {
    closeRef.current = onClose
  }, [onClose])

  useEffect(() => {
    const sheet = ref.current
    if (!sheet) return
    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null
    const bodyOverflow = document.body.style.overflow
    const htmlOverflow = document.documentElement.style.overflow
    document.body.style.overflow = 'hidden'
    document.documentElement.style.overflow = 'hidden'

    const first = focusable(sheet)[0] ?? sheet
    first.focus({ preventScroll: true })

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        closeRef.current()
        return
      }
      if (event.key !== 'Tab') return
      const items = focusable(sheet)
      if (!items.length) {
        event.preventDefault()
        sheet.focus()
        return
      }
      const start = items[0]
      const end = items[items.length - 1]
      const active = document.activeElement
      if (event.shiftKey && (active === start || !sheet.contains(active))) {
        event.preventDefault()
        end.focus()
      } else if (!event.shiftKey && (active === end || !sheet.contains(active))) {
        event.preventDefault()
        start.focus()
      }
    }

    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      document.body.style.overflow = bodyOverflow
      document.documentElement.style.overflow = htmlOverflow
      previous?.focus({ preventScroll: true })
    }
  }, [ref])
}
