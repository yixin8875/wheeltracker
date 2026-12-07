import { useEffect, useMemo, useRef, useState } from 'react';
import * as echarts from 'echarts/core';
import { ScatterChart } from 'echarts/charts';
import { GridComponent, LegendComponent, TooltipComponent } from 'echarts/components';
import { CanvasRenderer } from 'echarts/renderers';
import { ScatterChartIcon, TriangleAlert } from 'lucide-react';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardDescription, CardHeader, CardPanel, CardTitle } from '@/components/ui/card';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import type { Campaign, Entry } from './types';
import { money, percent, pnlLabel } from './lib';
import { chartPalette } from './chart-theme';
import { useIsDark } from './theme';

echarts.use([ScatterChart, GridComponent, TooltipComponent, LegendComponent, CanvasRenderer]);

const FONT = 'Inter, "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", sans-serif';

function utc(value: string) {
  return Date.parse(`${value}T00:00:00Z`);
}
function daysBetween(from: string, to: string) {
  return Math.max(0, Math.round((utc(to) - utc(from)) / 86_400_000));
}

interface Comparison {
  campaign: Campaign;
  days: number;
  realized: number;
  capital: number;
  returnPct: number | null;
}

/** Peak capital: open Put collateral plus the cost of shares at the latest
 * cost point of each day. It is an approximation of the money tied up. */
export function comparisonFor(campaign: Campaign, entries: Entry[], asOf: string): Comparison {
  const related = entries.filter(entry => entry.campaignId === campaign.id);
  const dates = new Set<string>([campaign.startedAt, campaign.endedAt ?? asOf]);
  for (const entry of related) {
    dates.add(entry.openedAt);
    if (entry.closedAt) dates.add(entry.closedAt);
  }
  for (const point of campaign.costPoints) dates.add(point.at);
  const costPoints = [...campaign.costPoints].sort((left, right) => left.at.localeCompare(right.at));
  let capital = 0;
  for (const date of [...dates].sort()) {
    const collateral = related
      .filter(entry => entry.openedAt <= date && (!entry.closedAt || entry.closedAt > date))
      .reduce((sum, entry) => sum + entry.collateral, 0);
    let sharesCost = 0;
    for (const point of costPoints) {
      if (point.at <= date) sharesCost = point.shares * point.costA;
      else break;
    }
    capital = Math.max(capital, collateral + sharesCost);
  }
  const realized = campaign.realizedPnl ?? campaign.premiumRealized + campaign.dividends + campaign.sharePnl + campaign.adjustments;
  const days = daysBetween(campaign.startedAt, campaign.endedAt ?? asOf);
  return { campaign, days, realized, capital, returnPct: capital > 0 ? realized / capital : null };
}

function escapeHtml(value: string) {
  return value.replace(/[&<>"']/g, character => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[character] ?? character));
}

export function CampaignCompare({ campaigns, entries, asOf }: { campaigns: Campaign[]; entries: Entry[]; asOf: string }) {
  const element = useRef<HTMLDivElement>(null);
  const [table, setTable] = useState(false);
  const dark = useIsDark();
  const palette = useMemo(() => chartPalette(dark), [dark]);
  const comparisons = useMemo(() => campaigns.map(campaign => comparisonFor(campaign, entries, asOf)), [campaigns, entries, asOf]);
  const comparable = comparisons.filter(item => item.returnPct != null);
  const insufficient = comparable.length < 2;
  const showTable = table || (campaigns.length > 0 && insufficient);
  const symbols = useMemo(() => [...new Set(campaigns.map(campaign => campaign.symbol))].sort(), [campaigns]);
  const colors = useMemo(() => new Map(symbols.map((symbol, index) => [symbol, palette.series[index % palette.series.length]])), [symbols, palette]);

  useEffect(() => {
    if (!element.current || showTable || !comparisons.length) return;
    const chart = echarts.init(element.current);
    const series = symbols.map(symbol => {
      const color = colors.get(symbol) ?? palette.series[0];
      return {
        name: symbol,
        type: 'scatter',
        symbolSize: 14,
        data: comparisons
          .filter(item => item.campaign.symbol === symbol && item.returnPct != null)
          .map(item => ({
            name: item.campaign.id,
            value: [item.days, Number(((item.returnPct ?? 0) * 100).toFixed(2))],
            itemStyle: {
              color: item.campaign.status === 'active' ? palette.activeDot : color,
              borderColor: color,
              borderWidth: 2,
            },
            comparison: item,
          })),
      };
    });
    chart.setOption({
      backgroundColor: 'transparent',
      textStyle: { color: palette.ink2, fontFamily: FONT, fontSize: 12 },
      grid: { left: 16, right: 24, top: 48, bottom: 16, containLabel: true },
      legend: { top: 4, itemWidth: 10, itemHeight: 10, itemGap: 16, textStyle: { color: palette.ink2, fontSize: 12 } },
      tooltip: {
        trigger: 'item',
        backgroundColor: palette.tooltipBg,
        borderColor: palette.tooltipBorder,
        borderWidth: 1,
        textStyle: { color: palette.ink, fontSize: 12 },
        extraCssText: palette.tooltipShadow,
        formatter: (parameter: unknown) => {
          const item = parameter as { data?: { comparison?: Comparison } };
          const comparison = item.data?.comparison;
          if (!comparison) return '';
          return [
            `<strong>${escapeHtml(comparison.campaign.symbol)} · ${comparison.days} 天</strong>`,
            `状态：${comparison.campaign.status === 'active' ? '进行中' : '已结束'}`,
            `已实现收益：${pnlLabel(comparison.realized)}`,
            `峰值投入：${money(comparison.capital)}`,
            `收益率：${percent(comparison.returnPct)}`,
            `周期：${comparison.campaign.cycles} 次了结`,
            comparison.campaign.status === 'active' ? `<span style="color:${palette.activeNote}">进行中收益不含未平仓权利金与浮盈亏</span>` : '',
          ].filter(Boolean).join('<br/>');
        },
      },
      xAxis: {
        type: 'value', name: '持续天数', nameLocation: 'middle', nameGap: 26, minInterval: 1,
        nameTextStyle: { color: palette.ink3, fontSize: 11 }, axisLine: { lineStyle: { color: palette.line } }, axisTick: { show: false },
        axisLabel: { color: palette.ink3, fontSize: 11 }, splitLine: { lineStyle: { color: palette.grid } },
      },
      yAxis: {
        type: 'value', name: '已实现收益率 %',
        nameTextStyle: { color: palette.ink3, fontSize: 11 }, axisLine: { show: false }, axisTick: { show: false },
        axisLabel: { color: palette.ink3, fontSize: 11, formatter: '{value}%' }, splitLine: { lineStyle: { color: palette.grid } },
      },
      series,
    });
    const observer = new ResizeObserver(() => chart.resize()); observer.observe(element.current);
    return () => { observer.disconnect(); chart.dispose(); };
  }, [comparisons, symbols, colors, showTable, palette]);

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base"><ScatterChartIcon className="size-4 text-muted-foreground" />战役对比</CardTitle>
        <CardDescription>{campaigns.length} 个战役 · {insufficient && campaigns.length > 0 ? '数据不足，先看明细' : '按标的着色'}</CardDescription>
      </CardHeader>
      <CardPanel className="space-y-3">
        <div className="flex flex-wrap items-center justify-end gap-3">
          <span className="compare-legend-note text-xs text-muted-foreground">
            {insufficient && campaigns.length > 0 ? '至少 2 个有投入资本的战役才能看出分布' : '空心为进行中 · 实心为已结束'}
          </span>
          {!insufficient && <Button variant="outline" size="sm" onClick={() => setTable(!table)}>{table ? '查看图表' : '查看数据'}</Button>}
        </div>
        {insufficient && campaigns.length > 0 && (
          <Alert variant="info">
            <AlertDescription>目前只有 {comparable.length} 个可比较战役。下面是精确数据；记录更多战役后会自动显示散点对比。</AlertDescription>
          </Alert>
        )}
        <p className="compare-note text-xs leading-relaxed text-muted-foreground">横轴为持续天数，纵轴为已实现收益 ÷ 峰值投入。峰值投入按每日未平仓 Put 占用资金加当日持股的纯股票成本取最大值；进行中战役的已实现收益不含未平仓权利金与股票浮盈亏。</p>
        {!campaigns.length ? (
          <p className="text-sm text-muted-foreground">记录第一笔卖 Put 或股票买入后，这里会显示历次战役的收益对比。</p>
        ) : showTable ? (
          <div key="compare-data" className="overflow-hidden rounded-xl border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>标的</TableHead>
                  <TableHead>起止</TableHead>
                  <TableHead className="text-right">天数</TableHead>
                  <TableHead>状态</TableHead>
                  <TableHead className="text-right">已实现收益</TableHead>
                  <TableHead className="text-right">峰值投入</TableHead>
                  <TableHead className="text-right">收益率</TableHead>
                  <TableHead className="text-right">周期</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {comparisons.map(item => (
                  <TableRow key={item.campaign.id}>
                    <TableCell className="font-medium">{item.campaign.symbol}</TableCell>
                    <TableCell className="num text-xs">{item.campaign.startedAt} → {item.campaign.endedAt ?? '进行中'}</TableCell>
                    <TableCell className="num text-right">{item.days}</TableCell>
                    <TableCell>
                      <div className="flex flex-wrap items-center gap-1">
                        <Badge variant="secondary" size="sm">{item.campaign.status === 'active' ? '进行中' : '已结束'}</Badge>
                        {item.campaign.status === 'active' && item.campaign.safetyMargin != null && item.campaign.safetyMargin < 0 && (
                          <Badge variant="warning" size="sm"><TriangleAlert className="size-3" />已跌破成本</Badge>
                        )}
                      </div>
                    </TableCell>
                    <TableCell className={`num text-right ${item.realized < 0 ? 'negative text-destructive-foreground' : 'positive text-success-foreground'}`}>{pnlLabel(item.realized)}</TableCell>
                    <TableCell className="num text-right">{item.capital > 0 ? money(item.capital) : '—'}</TableCell>
                    <TableCell className="num text-right">{percent(item.returnPct)}</TableCell>
                    <TableCell className="num text-right">{item.campaign.cycles}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        ) : (
          <div key="compare-plot" ref={element} className="compare-chart chart-surface" role="img" aria-label="战役散点图：横轴持续天数，纵轴已实现收益率，可切换数据表读取全部数值" />
        )}
      </CardPanel>
    </Card>
  );
}
