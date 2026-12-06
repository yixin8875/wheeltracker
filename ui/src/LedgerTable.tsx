import { useMemo, useState } from 'react';
import { ArrowDownIcon, ArrowUpDownIcon, ArrowUpIcon, DownloadIcon, FileSpreadsheetIcon } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import { NativeSelect } from '@/components/native-select';
import { cn } from '@/lib/utils';
import type { Entry } from './types';
import { downloadCsv, labels, money, percent } from './lib';
import { exportLedger } from './export';

const statusTone: Record<string, 'warning' | 'secondary' | 'info' | 'outline'> = {
  open: 'warning',
  closed: 'secondary',
  expired: 'outline',
  assigned: 'info',
};

type SortKey = 'openedAt' | 'contract' | 'premiumGross' | 'netPremium' | 'collateral' | 'daysHeld' | 'annualizedReturn';
type SortState = { key: SortKey; dir: 1 | -1 };

function sortValue(entry: Entry, key: SortKey): string | number | null {
  return entry[key] ?? null;
}

function SortHead({ label, column, sort, onSort, className }: {
  label: string;
  column: SortKey;
  sort: SortState | null;
  onSort: (key: SortKey) => void;
  className?: string;
}) {
  const active = sort?.key === column;
  return (
    <TableHead
      aria-sort={active ? (sort.dir === 1 ? 'ascending' : 'descending') : 'none'}
      className={className}
    >
      <button
        type="button"
        onClick={() => onSort(column)}
        className={cn(
          'inline-flex items-center gap-1 rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring',
          active && 'text-foreground',
        )}
      >
        {label}
        {active
          ? sort.dir === 1 ? <ArrowUpIcon className="size-3" /> : <ArrowDownIcon className="size-3" />
          : <ArrowUpDownIcon className="size-3 opacity-50" />}
      </button>
    </TableHead>
  );
}

export function LedgerTable({ entries, openCampaign }: { entries: Entry[]; openCampaign: (id: string) => void }) {
  const [symbol, setSymbol] = useState(''); const [status, setStatus] = useState(''); const [right, setRight] = useState(''); const [from, setFrom] = useState(''); const [until, setUntil] = useState('');
  const [sort, setSort] = useState<SortState | null>(null);
  const [showAll, setShowAll] = useState(false);
  const filtered = entries.filter(entry => entry.symbol.includes(symbol.trim().toUpperCase()) && (!status || entry.status === status) && (!right || entry.right === right) && (!from || entry.openedAt >= from) && (!until || entry.openedAt <= until));
  const sorted = useMemo(() => {
    if (!sort) return filtered;
    return [...filtered].sort((left, rightEntry) => {
      const leftValue = sortValue(left, sort.key);
      const rightValue = sortValue(rightEntry, sort.key);
      if (leftValue == null && rightValue == null) return 0;
      if (leftValue == null) return 1;
      if (rightValue == null) return -1;
      const order = typeof leftValue === 'number' && typeof rightValue === 'number'
        ? leftValue - rightValue
        : String(leftValue).localeCompare(String(rightValue), 'zh-CN');
      return order * sort.dir;
    });
  }, [filtered, sort]);
  const toggleSort = (key: SortKey) => setSort(current => current?.key === key
    ? { key, dir: current.dir === 1 ? -1 : 1 }
    : { key, dir: 1 });
  const exportRows = () => downloadCsv('wheel-ledger.csv', [
    ['开仓日期', '平仓日期', '标的', '合约', '方向', '手数', '每手股数', '状态', '毛权利金', '平仓成本', '费用', '净权利金', '占用资金', '天数', '年化收益率', '战役'],
    ...filtered.map(entry => [entry.openedAt, entry.closedAt, entry.symbol, entry.contract, entry.right, entry.qty, entry.multiplier, labels[entry.status], entry.premiumGross, entry.closeCost, entry.fees, entry.netPremium, entry.collateral, entry.daysHeld, entry.annualizedReturn, entry.campaignId]),
  ]);
  const realized = filtered.filter(entry => entry.status !== 'open').reduce((sum, entry) => sum + entry.netPremium, 0);
  const open = filtered.filter(entry => entry.status === 'open').reduce((sum, entry) => sum + entry.netPremium, 0);
  const reveal = !showAll ? 'hidden xl:table-cell' : undefined;

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <h2 className="font-heading text-base font-semibold">收租明细</h2>
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" size="sm" onClick={() => exportLedger(filtered)} disabled={!filtered.length}>
            <FileSpreadsheetIcon />
            导出 Excel
          </Button>
          <Button variant="outline" size="sm" onClick={exportRows} disabled={!filtered.length}>
            <DownloadIcon />
            导出 CSV
          </Button>
        </div>
      </div>

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
        <label className="grid gap-1.5 text-xs text-muted-foreground">
          标的
          <Input aria-label="收租标的筛选" placeholder="全部标的" value={symbol} onChange={e => setSymbol(e.target.value)} />
        </label>
        <label className="grid gap-1.5 text-xs text-muted-foreground">
          状态
          <NativeSelect aria-label="收租状态筛选" value={status} onChange={e => setStatus(e.target.value)}>
            <option value="">全部状态</option>
            {['open', 'closed', 'expired', 'assigned'].map(value => <option key={value} value={value}>{labels[value]}</option>)}
          </NativeSelect>
        </label>
        <label className="grid gap-1.5 text-xs text-muted-foreground">
          方向
          <NativeSelect aria-label="收租方向筛选" value={right} onChange={e => setRight(e.target.value)}>
            <option value="">Put 与 Call</option>
            <option value="P">Sell Put</option>
            <option value="C">Sell Call</option>
          </NativeSelect>
        </label>
        <label className="grid gap-1.5 text-xs text-muted-foreground">
          开仓自
          <Input aria-label="开仓起始日期" type="date" value={from} onChange={e => setFrom(e.target.value)} />
        </label>
        <label className="grid gap-1.5 text-xs text-muted-foreground">
          至
          <Input aria-label="开仓结束日期" type="date" value={until} onChange={e => setUntil(e.target.value)} />
        </label>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 xl:hidden">
        <p className="text-xs text-muted-foreground">
          {showAll ? '已显示全部列，可左右滑动查看。' : '左右滑动查看其余列；每手股数、费用和占用资金默认隐藏。'}
        </p>
        <Button variant="outline" size="xs" aria-pressed={showAll} onClick={() => setShowAll(value => !value)}>
          {showAll ? '收起隐藏列' : '显示全部列'}
        </Button>
      </div>
      <div className="overflow-hidden rounded-lg border bg-card">
        <Table>
          <TableHeader>
            <TableRow>
              <SortHead label="合约" column="contract" sort={sort} onSort={toggleSort} className="sticky left-0 z-20 border-r bg-card" />
              <SortHead label="开仓日期" column="openedAt" sort={sort} onSort={toggleSort} />
              <TableHead className="text-right">手数</TableHead>
              <TableHead className={cn('text-right', reveal)}>每手股数</TableHead>
              <TableHead>状态</TableHead>
              <SortHead label="毛权利金" column="premiumGross" sort={sort} onSort={toggleSort} className="text-right" />
              <TableHead className="text-right">平仓成本</TableHead>
              <TableHead className={cn('text-right', reveal)}>费用</TableHead>
              <SortHead label="净权利金" column="netPremium" sort={sort} onSort={toggleSort} className="text-right" />
              <SortHead label="占用资金" column="collateral" sort={sort} onSort={toggleSort} className={cn('text-right', reveal)} />
              <SortHead label="天数" column="daysHeld" sort={sort} onSort={toggleSort} className="text-right" />
              <SortHead label="年化" column="annualizedReturn" sort={sort} onSort={toggleSort} className="text-right" />
            </TableRow>
          </TableHeader>
          <TableBody>
            {sorted.map(entry => (
              <TableRow key={entry.id}>
                <TableCell className="sticky left-0 z-10 border-r bg-inherit">
                  <Button variant="link" size="sm" className="h-auto p-0 font-medium" onClick={() => openCampaign(entry.campaignId)}>{entry.contract}</Button>
                </TableCell>
                <TableCell>{entry.openedAt}</TableCell>
                <TableCell className="num text-right">{entry.qty}</TableCell>
                <TableCell className={cn('num text-right', reveal)}>{entry.multiplier}</TableCell>
                <TableCell><Badge variant={statusTone[entry.status] ?? 'secondary'} size="sm">{labels[entry.status]}</Badge></TableCell>
                <TableCell className="num text-right">{money(entry.premiumGross)}</TableCell>
                <TableCell className="num text-right">{money(entry.closeCost)}</TableCell>
                <TableCell className={cn('num text-right', reveal)}>{money(entry.fees)}</TableCell>
                <TableCell className={`num text-right ${entry.netPremium < 0 ? 'text-destructive-foreground' : ''}`}>{money(entry.netPremium)}</TableCell>
                <TableCell className={cn('num text-right', reveal)}>{money(entry.collateral)}</TableCell>
                <TableCell className="num text-right">{entry.daysHeld ?? '—'}</TableCell>
                <TableCell className={`num text-right ${entry.annualizedReturn != null && entry.annualizedReturn < 0 ? 'text-destructive-foreground' : ''}`}>{percent(entry.annualizedReturn)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>

      {!filtered.length && <p className="text-sm text-muted-foreground">没有符合筛选条件的收租记录。</p>}
      <div className="table-footer flex flex-wrap items-center gap-x-6 gap-y-2 text-sm text-muted-foreground">
        <span>{filtered.length} 笔记录</span>
        <span>已落袋净收租 <strong className="num font-medium text-foreground">{money(realized)}</strong></span>
        <span>未平仓净权利金 <strong className="num font-medium text-foreground">{money(open)}</strong></span>
      </div>
    </section>
  );
}
