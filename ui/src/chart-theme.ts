export interface ChartPalette {
  ink: string;
  ink2: string;
  ink3: string;
  line: string;
  grid: string;
  tooltipBg: string;
  tooltipBorder: string;
  tooltipShadow: string;
  dotBorder: string;
  bar: string;
  barEmphasis: string;
  series: string[];
  activeDot: string;
  activeNote: string;
  callStrike: string;
  costA: string;
  costB: string;
  costC: string;
}

/** Colors for the canvas charts. ECharts cannot resolve CSS custom
 * properties, so the light and dark palettes are kept here together. */
export function chartPalette(dark: boolean): ChartPalette {
  if (dark) {
    return {
      ink: '#f4f4f5',
      ink2: '#d4d4d8',
      ink3: '#a1a1aa',
      line: 'rgba(244, 244, 245, .20)',
      grid: 'rgba(244, 244, 245, .08)',
      tooltipBg: '#1c1c1e',
      tooltipBorder: 'rgba(244, 244, 245, .16)',
      tooltipShadow: 'box-shadow: 0 8px 24px rgba(0,0,0,.45); border-radius: 8px;',
      dotBorder: '#1c1c1e',
      bar: '#3f3f46',
      barEmphasis: '#52525b',
      series: ['#f4f4f5', '#d4d4d8', '#a1a1aa', '#fbbf24', '#2dd4bf', '#c4b5fd', '#fb923c', '#fb7185'],
      activeDot: '#1c1c1e',
      activeNote: '#fbbf24',
      callStrike: '#fbbf24',
      costA: '#a1a1aa',
      costB: '#fafafa',
      costC: '#71717a',
    };
  }
  return {
    ink: '#18181b',
    ink2: '#52525b',
    ink3: '#71717a',
    line: 'rgba(24, 24, 27, .18)',
    grid: 'rgba(24, 24, 27, .07)',
    tooltipBg: '#ffffff',
    tooltipBorder: 'rgba(24, 24, 27, .18)',
    tooltipShadow: 'box-shadow: 0 8px 24px rgba(24,24,27,.10); border-radius: 8px;',
    dotBorder: '#ffffff',
    bar: '#e4e4e7',
    barEmphasis: '#d4d4d8',
    series: ['#18181b', '#52525b', '#71717a', '#a16207', '#0f766e', '#6d28d9', '#b45309', '#9f1239'],
    activeDot: '#ffffff',
    activeNote: '#a16207',
    callStrike: '#a16207',
    costA: '#a1a1aa',
    costB: '#18181b',
    costC: '#d4d4d8',
  };
}
