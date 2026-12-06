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
      ink: '#f5f5f7',
      ink2: '#d4d4d8',
      ink3: '#a1a1a6',
      line: 'rgba(245, 245, 247, .20)',
      grid: 'rgba(245, 245, 247, .08)',
      tooltipBg: '#2c2c2e',
      tooltipBorder: 'rgba(245, 245, 247, .16)',
      tooltipShadow: 'box-shadow: 0 8px 24px rgba(0,0,0,.45); border-radius: 10px;',
      dotBorder: '#2c2c2e',
      bar: '#3f3f46',
      barEmphasis: '#52525b',
      series: ['#f5f5f7', '#d4d4d8', '#a1a1a6', '#fbbf24', '#2dd4bf', '#c4b5fd', '#fb923c', '#fb7185'],
      activeDot: '#2c2c2e',
      activeNote: '#fbbf24',
      callStrike: '#fbbf24',
      costA: '#a1a1aa',
      costB: '#fafafa',
      costC: '#71717a',
    };
  }
  return {
    ink: '#1d1d1f',
    ink2: '#52525b',
    ink3: '#71717a',
    line: 'rgba(29, 29, 31, .18)',
    grid: 'rgba(29, 29, 31, .07)',
    tooltipBg: '#ffffff',
    tooltipBorder: 'rgba(29, 29, 31, .18)',
    tooltipShadow: 'box-shadow: 0 8px 24px rgba(29,29,31,.10); border-radius: 10px;',
    dotBorder: '#ffffff',
    bar: '#e4e4e7',
    barEmphasis: '#d4d4d8',
    series: ['#1d1d1f', '#52525b', '#71717a', '#a16207', '#0f766e', '#6d28d9', '#b45309', '#9f1239'],
    activeDot: '#ffffff',
    activeNote: '#a16207',
    callStrike: '#a16207',
    costA: '#a1a1aa',
    costB: '#1d1d1f',
    costC: '#d4d4d8',
  };
}
