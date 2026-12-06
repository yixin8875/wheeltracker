import { useState } from 'react';
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from 'lucide-react';
import { Card, CardDescription, CardHeader, CardPanel, CardTitle } from '@/components/ui/card';
import { cn } from '@/lib/utils';
import { getThemePreference, setThemePreference, type Theme } from './theme';

const OPTIONS: { value: Theme; label: string; hint: string; icon: typeof SunIcon }[] = [
  { value: 'auto', label: '跟随系统', hint: '随 Windows 的外观设置切换。', icon: MonitorIcon },
  { value: 'light', label: '浅色', hint: '始终使用浅色界面。', icon: SunIcon },
  { value: 'dark', label: '深色', hint: '始终使用深色界面。', icon: MoonIcon },
];

export function AppearanceSettings() {
  const [theme, setTheme] = useState<Theme>(getThemePreference);

  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">外观</CardTitle>
        <CardDescription>选择浅色或深色，或让应用跟随系统。深色模式会同步调整图表配色。</CardDescription>
      </CardHeader>
      <CardPanel className="space-y-4">
        <div className="grid gap-2 sm:grid-cols-3" role="group" aria-label="外观">
          {OPTIONS.map(option => {
            const selected = theme === option.value;
            const Icon = option.icon;
            return (
              <button
                key={option.value}
                type="button"
                aria-pressed={selected}
                onClick={() => {
                  setThemePreference(option.value);
                  setTheme(option.value);
                }}
                className={cn(
                  'flex min-h-20 flex-col items-start gap-2 rounded-xl border p-3 text-left transition-colors',
                  'outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background',
                  selected ? 'border-ring bg-muted/60' : 'bg-card hover:bg-muted/40',
                )}
              >
                <span className="flex w-full items-center justify-between gap-2">
                  <Icon className="size-4 text-muted-foreground" aria-hidden="true" />
                  {selected && <CheckIcon className="size-4 text-foreground" aria-hidden="true" />}
                </span>
                <span className="text-sm font-medium text-foreground">{option.label}</span>
                <span className="text-xs leading-relaxed text-muted-foreground">{option.hint}</span>
              </button>
            );
          })}
        </div>
        <p className="text-xs leading-relaxed text-muted-foreground">
          外观偏好保存在本机，不会上传。图表、表格和输入框会一起切换。
        </p>
      </CardPanel>
    </Card>
  );
}
