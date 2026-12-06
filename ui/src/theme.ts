import { useEffect, useState } from 'react';

export type Theme = 'auto' | 'light' | 'dark';

const STORAGE_KEY = 'wheel-theme';
const THEME_EVENT = 'wheel-theme-change';

export function getThemePreference(): Theme {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    return stored === 'light' || stored === 'dark' ? stored : 'auto';
  } catch {
    return 'auto';
  }
}

function prefersDark(): boolean {
  return typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function applyTheme(theme: Theme = getThemePreference()): void {
  const dark = theme === 'dark' || (theme === 'auto' && prefersDark());
  document.documentElement.classList.toggle('dark', dark);
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', dark ? '#1e1e1e' : '#ececec');
  window.dispatchEvent(new Event(THEME_EVENT));
}

export function setThemePreference(theme: Theme): void {
  try {
    localStorage.setItem(STORAGE_KEY, theme);
  } catch {
    /* Storage can be unavailable in a locked-down webview. */
  }
  applyTheme(theme);
}

let media: MediaQueryList | null = null;

/** Apply the saved preference before React paints, and keep `auto` in sync
 * with the operating system for the lifetime of the window. */
export function initTheme(): void {
  applyTheme();
  if (media || typeof window === 'undefined') return;
  media = window.matchMedia('(prefers-color-scheme: dark)');
  media.addEventListener('change', () => {
    if (getThemePreference() === 'auto') applyTheme('auto');
  });
}

/** Re-render a canvas chart when the effective appearance changes. */
export function useIsDark(): boolean {
  const [dark, setDark] = useState(() => document.documentElement.classList.contains('dark'));
  useEffect(() => {
    const update = () => setDark(document.documentElement.classList.contains('dark'));
    window.addEventListener(THEME_EVENT, update);
    return () => window.removeEventListener(THEME_EVENT, update);
  }, []);
  return dark;
}
