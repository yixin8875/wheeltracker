import { useEffect, useState, type FormEvent } from 'react';
import { ChevronDown, ListFilter, Undo2 } from 'lucide-react';
import { Alert } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardDescription, CardHeader, CardPanel, CardTitle } from '@/components/ui/card';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import { cn } from '@/lib/utils';
import type { AccountingSettings, CallScenario, EventRow } from './types';
import { api, desktop, labels, money, pnlLabel, signedMoney } from './lib';

export function AccountingPreferences({ settings, onSaved }: { settings: AccountingSettings | null; onSaved: (settings: AccountingSettings) => Promise<void> | void }) {
  const [includeDividends, setIncludeDividends] = useState(settings?.includeDividendsInCost ?? false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { setIncludeDividends(settings?.includeDividendsInCost ?? false); }, [settings?.includeDividendsInCost]);
  async function save(event: FormEvent) {
    event.preventDefault();
    if (busy || !settings) return;
    setBusy(true); setError('');
    try {
      const result = await api<AccountingSettings>('set_settings', { includeDividendsInCost: includeDividends });
      await onSaved(result);
    } catch (failure) { setError(String(failure)); }
    finally { setBusy(false); }
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">成本口径</CardTitle>
        <CardDescription>对全部战役生效</CardDescription>
      </CardHeader>
      <CardPanel>
        {error && <Alert variant="error" role="alert" className="negative mb-3">{error}</Alert>}
        <form onSubmit={save} className="accounting-preferences space-y-4">
          <label className="check flex items-center gap-2 text-sm">
            <input type="checkbox" className="size-3.5 rounded border-input accent-primary" checked={includeDividends} disabled={!desktop || !settings || busy} onChange={event => setIncludeDividends(event.target.checked)} />
            分红计入有效成本
          </label>
          <p className="text-xs leading-relaxed text-muted-foreground">开启后，已收到的分红会摊薄 B 和 C′ 每股成本，历史成本图也会重新计算。A 纯股票成本保持原口径。</p>
          <p className="text-xs leading-relaxed text-muted-foreground">分红始终计入战役总收益；这个开关只决定成本的展示口径，默认关闭。</p>
          <Button type="submit" disabled={!desktop || !settings || busy || includeDividends === settings.includeDividendsInCost}>{busy ? '保存中…' : '保存成本设置'}</Button>
        </form>
      </CardPanel>
    </Card>
  );
}

type TimelineMeta = { node: string; tag: string };

const TIMELINE_META: Record<string, TimelineMeta> = {
  option_open_short: { node: 'size-2.5 rounded-full border-2 border-card bg-banked', tag: '收租' },
  option_close: { node: 'size-2.5 rounded-full border-2 border-foreground bg-card', tag: '平仓' },
  option_expire: { node: 'size-2.5 rounded-full border-2 border-banked/60 bg-card', tag: '落袋' },
  option_assign: { node: 'size-3 rotate-45 rounded-[2px] border-2 border-card bg-warning', tag: '指派' },
  shares_buy: { node: 'size-2.5 rounded-full border-2 border-foreground bg-card', tag: '建仓' },
  shares_sell: { node: 'size-2.5 rounded-full border-2 border-card bg-banked', tag: '卖出' },
  dividend: { node: 'size-2 rounded-full border-2 border-card bg-banked', tag: '分红' },
  fee: { node: 'size-2 rounded-full border-2 border-card bg-muted-foreground/40', tag: '费用' },
  adjustment: { node: 'size-2 rounded-full border-2 border-card bg-muted-foreground/40', tag: '调整' },
  interest: { node: 'size-2 rounded-full border-2 border-card bg-muted-foreground/40', tag: '利息' },
  stock_split: { node: 'size-2.5 rounded-full border-2 border-info bg-card', tag: '拆股' },
};

const DEFAULT_TIMELINE_META: TimelineMeta = {
  node: 'size-2.5 rounded-full border-2 border-card bg-muted-foreground/40',
  tag: '',
};

const KEY_EVENT_KINDS = new Set(['option_open_short', 'option_close', 'option_assign', 'shares_sell']);

function cashText(value: number | undefined) {
  if (value == null || Math.abs(value) < 0.005) return '—';
  return signedMoney(value).replace(/^-\$/, '−$');
}

function eventSubject(event: EventRow) {
  if (event.kind.startsWith('option_')) {
    return `${event.symbol} ${event.expiry} ${event.strike}${event.right}`;
  }
  return event.symbol || '账户级';
}

function eventDetail(event: EventRow) {
  if (event.kind === 'stock_split') {
    return `${event.splitNumerator} : ${event.splitDenominator}${event.splitCashInLieu != null ? ` · 零股补偿 ${money(event.splitCashInLieu)}` : ''}`;
  }
  if (['fee', 'adjustment', 'interest'].includes(event.kind)) return '';
  const option = event.kind.startsWith('option_');
  const parts = [`${event.qty} ${option ? '手' : '股'}`];
  if (['option_open_short', 'option_close', 'shares_buy', 'shares_sell', 'dividend'].includes(event.kind)) {
    parts.push(`每股 ${money(event.price)}`);
  }
  if (event.fees > 0) parts.push(`费用 ${money(event.fees)}`);
  return parts.join(' · ');
}

function monthGroups(events: EventRow[]) {
  const groups: { key: string; label: string; events: EventRow[] }[] = [];
  for (const event of events) {
    const key = event.date.slice(0, 7);
    let group = groups[groups.length - 1];
    if (!group || group.key !== key) {
      const [year, month] = key.split('-');
      group = { key, label: `${year} 年 ${Number(month)} 月`, events: [] };
      groups.push(group);
    }
    group.events.push(event);
  }
  return groups;
}

export function CampaignTimeline({ events, campaignStatus, onUndo }: { events: EventRow[]; campaignStatus?: string; onUndo?: (id: string) => void }) {
  const [keyOnly, setKeyOnly] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
  const visibleEvents = keyOnly ? events.filter(event => KEY_EVENT_KINDS.has(event.kind)) : events;
  const groups = monthGroups(visibleEvents);
  const settleId = campaignStatus === 'closed'
    ? [...events].reverse().find(event => event.kind === 'shares_sell')?.id
    : undefined;

  function toggleMonth(month: string) {
    setCollapsed(current => {
      const next = new Set(current);
      if (next.has(month)) next.delete(month); else next.add(month);
      return next;
    });
  }

  return (
    <Card render={<section />}>
      <CardHeader>
        <CardTitle className="text-base">战役事件时间轴</CardTitle>
        <CardDescription>{events.length} 笔交易 · 按交易日期排序</CardDescription>
      </CardHeader>
      <CardPanel>
        {!events.length ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>本轮暂无交易事件</EmptyTitle>
              <EmptyDescription>录入平仓、指派或分红后，会在这里形成时间轴。</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <>
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <Button variant={keyOnly ? 'secondary' : 'outline'} size="xs" aria-pressed={keyOnly} onClick={() => setKeyOnly(value => !value)}>
                <ListFilter />
                只看关键节点
              </Button>
              {keyOnly && <span className="text-xs text-muted-foreground">{visibleEvents.length} / {events.length} 笔</span>}
            </div>
            {!groups.length ? (
              <p className="text-sm text-muted-foreground">本轮没有卖出开仓、平仓、指派或卖出股票事件。关闭筛选可查看全部 {events.length} 笔。</p>
            ) : (
              <div className="event-timeline">
                {groups.map((group, groupIndex) => {
                  const isCollapsed = collapsed.has(group.key);
                  return (
                    <section key={group.key} className={groupIndex > 0 ? 'mt-5' : undefined} aria-label={`${group.label}事件`}>
                      <header className="timeline-month-header">
                        <button
                          type="button"
                          className="inline-flex items-center gap-1 rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-card"
                          aria-expanded={!isCollapsed}
                          aria-controls={`timeline-month-${group.key}`}
                          onClick={() => toggleMonth(group.key)}
                        >
                          <ChevronDown className={cn('size-3.5 shrink-0 transition-transform', isCollapsed && '-rotate-90')} aria-hidden="true" />
                          <strong>{group.label}</strong>
                        </button>
                        <span className="num">{group.events.length} 笔</span>
                      </header>
                      {!isCollapsed && (
                        <ol id={`timeline-month-${group.key}`} className="timeline-list">
                          {group.events.map((event, index) => {
                            const meta = TIMELINE_META[event.kind] ?? DEFAULT_TIMELINE_META;
                            const isKey = event.kind === 'option_assign' || event.id === settleId;
                            const amount = cashText(event.cashFlow);
                            const tone = event.cashFlow == null || Math.abs(event.cashFlow) < 0.005
                              ? 'text-muted-foreground'
                              : event.cashFlow > 0 ? 'text-banked' : 'text-foreground';
                            const showDate = index === 0 || group.events[index - 1].date !== event.date;
                            const detailText = eventDetail(event);
                            return (
                              <li key={event.id} className={cn('timeline-item group', isKey && 'is-key')}>
                                {showDate ? (
                                  <time dateTime={event.date} className="num pt-0.5 text-xs text-muted-foreground">{event.date.slice(5)}</time>
                                ) : (
                                  <>
                                    <span aria-hidden="true" className="pt-0.5 text-center text-xs text-muted-foreground/40">·</span>
                                    <time dateTime={event.date} className="sr-only">{event.date}</time>
                                  </>
                                )}
                                <span className="timeline-rail" aria-hidden="true">
                                  <span className={cn('timeline-node', meta.node)} />
                                </span>
                                <div className="timeline-event min-w-0">
                                  <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5">
                                    <strong className="text-sm font-medium">{labels[event.kind] ?? event.kind}</strong>
                                    <span className="min-w-0 truncate text-sm text-muted-foreground">{eventSubject(event)}</span>
                                    {event.kind === 'option_assign' && <Badge variant="warning" size="sm">关键节点</Badge>}
                                    {event.id === settleId && event.kind !== 'option_assign' && <Badge variant="secondary" size="sm">结算</Badge>}
                                  </div>
                                  {detailText && <p className="mt-0.5 text-xs text-muted-foreground">{detailText}</p>}
                                  {event.note && <p className="timeline-note mt-0.5 text-xs text-muted-foreground">{event.note}</p>}
                                </div>
                                <div className="flex flex-col items-end gap-0.5 pt-0.5 text-right">
                                  <span className={cn('num text-sm font-medium', tone)}>{amount}</span>
                                  <span className="text-[11px] leading-none text-muted-foreground">{meta.tag}</span>
                                </div>
                                <div className="flex justify-end pt-0.5">
                                  {onUndo && (
                                    <Button
                                      variant="ghost"
                                      size="icon-xs"
                                      className="timeline-undo opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 pointer-coarse:opacity-100"
                                      aria-label="撤销"
                                      title="撤销"
                                      onClick={() => onUndo(event.id)}
                                    >
                                      <Undo2 />
                                    </Button>
                                  )}
                                </div>
                              </li>
                            );
                          })}
                        </ol>
                      )}
                    </section>
                  );
                })}
              </div>
            )}
          </>
        )}
      </CardPanel>
    </Card>
  );
}

export function CallAssignmentScenarios({ scenarios }: { scenarios: CallScenario[] }) {
  return (
    <Card render={<section />}>
      <CardHeader>
        <CardTitle className="text-base">被 Call 走收益预览</CardTitle>
        <CardDescription>仅作情景估算</CardDescription>
      </CardHeader>
      <CardPanel className="space-y-4">
        <p className="text-xs leading-relaxed text-muted-foreground">每种情景独立假设该 Call 的全部未平仓手数按行权价被指派，未来指派费用按 $0 估算。预览不会写入交易，也不预测实际指派。</p>
        {!scenarios.length ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>本轮没有未平仓 Call</EmptyTitle>
              <EmptyDescription>持有股票并卖出 Call 后，可在这里预览指派收益。</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div className="call-scenarios grid gap-3 lg:grid-cols-2">
            {scenarios.map(scenario => (
              <article key={scenario.contract} className="call-scenario space-y-3 rounded-xl border bg-card p-4">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div>
                    <h3 className="font-heading text-sm font-semibold">{scenario.contract}</h3>
                    <p className="text-xs text-muted-foreground">{scenario.qty} 手 · 卖出 {scenario.sharesSold} 股 @ {money(scenario.strike)}</p>
                  </div>
                  <Badge variant={scenario.closesCampaign ? 'secondary' : 'warning'} size="sm">{scenario.closesCampaign ? '本轮结算' : '部分指派'}</Badge>
                </div>
                <dl className="scenario-values grid grid-cols-2 gap-x-4 gap-y-3">
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">卖股净收入</dt><dd className="num text-sm font-medium">{money(scenario.saleProceeds)}</dd></div>
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">累计股票已实现盈亏</dt><dd className="num text-sm font-medium">{pnlLabel(scenario.sharePnl)}</dd></div>
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">累计已落袋期权净收益</dt><dd className="num text-sm font-medium">{money(scenario.premiumRealized)}</dd></div>
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">累计分红</dt><dd className="num text-sm font-medium">{money(scenario.dividends)}</dd></div>
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">现金调整及独立费用</dt><dd className="num text-sm font-medium">{money(scenario.adjustments)}</dd></div>
                  <div className="grid gap-0.5"><dt className="text-xs text-muted-foreground">预估本次指派费用</dt><dd className="num text-sm font-medium">{money(scenario.assignmentFees)}</dd></div>
                </dl>
                <div className="scenario-total flex items-baseline justify-between gap-2 border-t pt-3">
                  <span className="text-xs text-muted-foreground">{scenario.closesCampaign ? '预计本轮总收益' : '指派后累计已实现收益'}</span>
                  <strong className="num text-lg font-semibold tracking-tight">{money(scenario.realizedTotal)}</strong>
                </div>
                {!scenario.closesCampaign && <p className="text-xs leading-relaxed text-muted-foreground">仍持有 {scenario.remainingShares} 股、{scenario.remainingContracts} 手期权。本数值不含剩余股票浮盈亏及未平仓权利金，不代表本轮最终总收益。</p>}
              </article>
            ))}
          </div>
        )}
      </CardPanel>
    </Card>
  );
}
