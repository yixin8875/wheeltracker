import { useCallback, useEffect, useRef, useState } from 'react';
import { LayoutDashboard, Layers, BookOpen, Plus, AlarmClock, RefreshCw, ArrowLeft, ChevronRight, Activity, Upload, ChartColumn, Wallet, Radar, Search, StickyNote, TriangleAlert } from 'lucide-react';
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty';
import { Separator } from '@/components/ui/separator';
import { SidebarInset, SidebarProvider, SidebarTrigger, useSidebar } from '@/components/ui/sidebar';
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table';
import { ToastProvider } from '@/components/ui/toast';
import { AppSidebar, type NavGroup } from '@/components/app-sidebar';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { NativeSelect } from '@/components/native-select';
import { Footnote } from '@/components/page-kit';
import { cn } from '@/lib/utils';
import { MarketPage, usePortfolioQuotes, latestPrice, quoteTime } from './MarketData';
import type { Account, AllAccountsOverview, AllAccountsReports, AllHoldings, AnnualReport, AppInfo, Campaign, CampaignNote, Dashboard, Detail, EventRow, InsightItem, Ledger, MonthlyIncome, NewEvent, OnboardingStatus, Position, Price, RestoreStatus, TodoView } from './types';
import { api, chainStatusLabel, chainTime, desktop, isMacOS, labels, modShortcut, money, percent, pnlLabel, pnlTone, today } from './lib';
import { installAppMenu, type AppCommand } from './app-menu';
import { CostChart } from './CostChart';
import { LedgerTable } from './LedgerTable';
import { EventLog } from './EventLog';
import { EntryForm, type NextLeg } from './EntryForm';
import { AccountingPreferences, CampaignTimeline, CallAssignmentScenarios } from './CampaignInsights';
import type { AccountingSettings } from './types';
import { ImportWizard } from './ImportWizard';
import { ReminderCard, ReminderPreferences, reminderPositions } from './Reminders';
import { ExpiryCalendar } from './ExpiryCalendar';
import { ExpiryCenter } from './ExpiryCenter';
import { CampaignCompare } from './CampaignCompare';
import { SettingsData } from './SettingsData';
import { VisionSettings } from './VisionSettings';
import { AccountsPanel } from './Accounts';
import { AccountCashPanel, ReconcileModal } from './AccountCash';
import { AccountsOverview } from './AccountsOverview';
import { AllHoldingsPage } from './AllHoldings';
import { MonthlyIncomeReport } from './MonthlyIncome';
import { AnnualReportPage } from './AnnualReport';
import { Updater } from './Updater';
import { UpdateProvider } from './update';
import { AppearanceSettings } from './Appearance';
import { AboutPanel } from './AboutPanel';
import { CostReduction } from './CostReduction';
import { TodoCard } from './TodoCard';
import { WatchlistScan } from './WatchlistScan';
import { AuditLogPage } from './AuditLog';
import { GlossaryTerm } from './glossary';
import { OnboardingGuide } from './Onboarding';
import { CommandPalette } from './CommandPalette';
import { CampaignNotes } from './CampaignNotes';
import { useOptionQuotes } from './hooks/useOptionQuotes';

const ACCOUNT_KEY = 'wheel.account';
type Page = 'dashboard' | 'positions' | 'cost' | 'watchlist' | 'ledger' | 'audit' | 'entry' | 'import' | 'overview' | 'holdings' | 'expiry' | 'calendar' | 'reports' | 'market' | 'settings' | 'detail';
type ReportTab = 'income' | 'annual' | 'compare';
const navigation: NavGroup[] = [
  { id: 'daily', title: '今日', items: [
    { id: 'dashboard', label: '仪表盘', icon: LayoutDashboard },
    { id: 'positions', label: '当前持仓', icon: Layers },
    { id: 'expiry', label: '到期处理', icon: AlarmClock },
  ] },
  { id: 'analysis', title: '分析', items: [
    { id: 'cost', label: '降本扫描', icon: Radar },
    { id: 'watchlist', label: '新开仓扫描', icon: Search },
    { id: 'reports', label: '报告', icon: ChartColumn },
  ] },
  { id: 'books', title: '账本', items: [
    { id: 'ledger', label: '收租台账', icon: BookOpen },
  ] },
  { id: 'accounts', title: '账户', items: [
    { id: 'overview', label: '总览', icon: Wallet },
  ] },
];
const SECTION_PAGES: Record<string, Page[]> = {
  ledger: ['ledger', 'audit'],
  expiry: ['expiry', 'calendar'],
  overview: ['overview', 'holdings'],
};
const PAGE_TITLES: Record<Page, string> = {
  dashboard: '仪表盘', positions: '当前持仓', cost: '降本扫描', watchlist: '新开仓扫描',
  ledger: '收租台账', audit: '审计日志', entry: '记一笔', import: '导入',
  overview: '账户总览', holdings: '跨账户持仓', expiry: '到期处理', calendar: '到期日历',
  reports: '报告', market: '行情', settings: '设置', detail: '战役详情',
};
type CampaignSort = 'default' | 'urgency' | 'pnl' | 'expiry';
function campaignExpiry(campaign: Campaign) {
  return campaign.nextOption?.expiry ?? '9999-12-31';
}
function campaignPnl(campaign: Campaign) {
  return campaign.realizedPnl ?? campaign.premiumRealized + campaign.sharePnl + campaign.dividends + campaign.adjustments;
}

function SummaryStrip({ data }: { data: Dashboard | null }) {
  const items = [
    { label: <GlossaryTerm id="premiumRealized" />, value: money(data?.summary.premiumRealized ?? 0), hint: '已经了结的期权净收入' },
    { label: <GlossaryTerm id="premiumOpen" />, value: money(data?.summary.premiumOpen ?? 0), hint: `${data?.summary.openContracts ?? 0} 手合约仍待了结` },
    { label: <GlossaryTerm id="collateral" />, value: money(data?.summary.collateral ?? 0), hint: '按行权价计算' },
    {
      label: '进行中的战役',
      value: <>{data?.summary.activeCampaigns ?? 0}<span className="ml-1 text-xs font-normal text-muted-foreground">个</span></>,
      hint: `持股共 ${data?.summary.sharesHeld ?? 0} 股`,
    },
  ];
  return (
    <div role="group" aria-label="账户摘要" className="grid gap-px overflow-hidden rounded-lg border bg-border sm:grid-cols-2 xl:grid-cols-4">
      {items.map((item, index) => (
        <div key={index} className="min-w-0 bg-card px-4 py-3">
          <p className="text-xs text-muted-foreground">{item.label}</p>
          <p className={cn('num mt-0.5 text-lg font-semibold tracking-tight', index === 0 && 'text-banked')}>{item.value}</p>
          <p className="text-xs text-muted-foreground">{item.hint}</p>
        </div>
      ))}
    </div>
  );
}

/** Scroll edge for the toolbar's hairline: no border at rest, a Mac-like rule once content moves under it. */
function useScrolled(threshold = 4) {
  const [scrolled, setScrolled] = useState(false);
  useEffect(() => {
    const onScroll = () => setScrolled(window.scrollY > threshold);
    onScroll();
    window.addEventListener('scroll', onScroll, { passive: true });
    return () => window.removeEventListener('scroll', onScroll);
  }, [threshold]);
  return scrolled;
}

/** Bridges native View-menu commands to the sidebar provider's own toggle. */
function SidebarCommandBridge() {
  const { toggleSidebar } = useSidebar();
  useEffect(() => {
    const toggle = () => toggleSidebar();
    window.addEventListener('wheel:toggle-sidebar', toggle);
    return () => window.removeEventListener('wheel:toggle-sidebar', toggle);
  }, [toggleSidebar]);
  return null;
}

export default function App() {
  const [page, setPage] = useState<Page>('dashboard');
  const [data, setData] = useState<Dashboard | null>(null);
  const [ledger, setLedger] = useState<Ledger | null>(null);
  const [income, setIncome] = useState<MonthlyIncome | null>(null);
  const [annual, setAnnual] = useState<AnnualReport | null>(null);
  const [positions, setPositions] = useState<Position[]>([]);
  const [events, setEvents] = useState<EventRow[]>([]);
  const [prices, setPrices] = useState<Price[]>([]);
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [accountId, setAccountId] = useState(() => {
    try { return localStorage.getItem(ACCOUNT_KEY) ?? 'main'; } catch { return 'main'; }
  });
  const [settings, setSettings] = useState<AccountingSettings | null>(null);
  const [overview, setOverview] = useState<AllAccountsOverview | null>(null);
  const [overviewBusy, setOverviewBusy] = useState(false);
  const [overviewError, setOverviewError] = useState('');
  const [holdings, setHoldings] = useState<AllHoldings | null>(null);
  const [holdingsBusy, setHoldingsBusy] = useState(false);
  const [holdingsError, setHoldingsError] = useState('');
  const [restoreStatus, setRestoreStatus] = useState<RestoreStatus | null>(null);
  const [todos, setTodos] = useState<TodoView | null>(null);
  const [allReports, setAllReports] = useState<AllAccountsReports | null>(null);
  const [allReportsBusy, setAllReportsBusy] = useState(false);
  const [allReportsError, setAllReportsError] = useState('');
  const [reportScope, setReportScope] = useState<'account' | 'all'>('account');
  const [campaignSort, setCampaignSort] = useState<CampaignSort>('default');
  const [notes, setNotes] = useState<Record<string, CampaignNote>>({});
  const [searchOpen, setSearchOpen] = useState(false);
  const [onboarding, setOnboarding] = useState<OnboardingStatus | null>(null);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [scanCampaign, setScanCampaign] = useState<string | null>(null);
  const [initial, setInitial] = useState<Partial<NewEvent>>();
  const [initialRoll, setInitialRoll] = useState(false);
  const [initialNext, setInitialNext] = useState<Partial<NextLeg>>();
  const [editingId, setEditingId] = useState<string | null>(null);
  const [entryKey, setEntryKey] = useState(0);
  const [error, setError] = useState(''); const [notice, setNotice] = useState('');
  const [busy, setBusy] = useState(false); const [archive, setArchive] = useState(false); const [symbol, setSymbol] = useState('');
  const [pendingDelete, setPendingDelete] = useState<string | null>(null); const [deleting, setDeleting] = useState(false);
  const [reconcileOpen, setReconcileOpen] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const generation = useRef(0); const detailGeneration = useRef(0);
  const scrolled = useScrolled();
  const loadOverview = useCallback(async () => {
    if (!desktop) return;
    setOverviewBusy(true); setOverviewError('');
    try { setOverview(await api<AllAccountsOverview>('all_accounts_overview')); }
    catch (failure) { setOverview(null); setOverviewError(String(failure)); }
    finally { setOverviewBusy(false); }
  }, []);
  const loadHoldings = useCallback(async () => {
    if (!desktop) return;
    setHoldingsBusy(true); setHoldingsError('');
    try { setHoldings(await api<AllHoldings>('all_holdings_overview')); }
    catch (failure) { setHoldings(null); setHoldingsError(String(failure)); }
    finally { setHoldingsBusy(false); }
  }, []);
  const reload = useCallback(async () => {
    if (!desktop) return false;
    const current = ++generation.current; setBusy(true); setError('');
    try {
      const scope = { accountId };
      const [dashboard, book, options, history, report, annualReport, quotes, preferences, metadata, restore] = await Promise.all([
        api<Dashboard>('dashboard', scope), api<Ledger>('ledger', scope), api<Position[]>('positions', scope), api<EventRow[]>('list_events', scope), api<MonthlyIncome>('monthly_income', scope), api<AnnualReport>('annual_report', scope), api<Price[]>('list_prices'), api<AccountingSettings>('get_settings'),
        api<AppInfo>('app_info').then(value => ({ value, error: '' }), failure => ({ value: null, error: String(failure) })),
        api<RestoreStatus>('restore_status').catch(() => null),
      ]);
      if (current !== generation.current) return false;
      setData(dashboard); setLedger(book); setIncome(report); setAnnual(annualReport); setPositions(options.sort((a, b) => a.expiry.localeCompare(b.expiry))); setEvents(history); setPrices(quotes); setSettings(preferences); setUnavailable(false);
      setRestoreStatus(restore ?? { pending: null, lastResult: null, failed: [] });
      if (metadata.value) setInfo(metadata.value);
      else setError(`账本已更新，但应用信息读取失败：${metadata.error}`);
      return true;
    } catch (failure) {
      if (current === generation.current) {
        detailGeneration.current++;
        setData(null); setLedger(null); setIncome(null); setAnnual(null); setPositions([]); setEvents([]); setPrices([]); setDetail(null); setUnavailable(true); setError(String(failure));
      }
      return false;
    } finally { if (current === generation.current) setBusy(false); }
  }, [accountId]);
  const activeSymbols = [...new Set((data?.campaigns ?? []).filter(campaign => campaign.status === 'active').map(campaign => campaign.symbol))];
  const overdueCount = positions.filter(position => position.daysLeft < 0).length;
  const market = usePortfolioQuotes(activeSymbols, reload);
  const optionQuotes = useOptionQuotes(
    positions.map(position => ({ symbol: position.symbol, expiry: position.expiry })),
    reload,
    page === 'positions' && !restoreStatus?.pending,
  );
  const [settingsTab, setSettingsTab] = useState<'accounting' | 'accounts' | 'reminders' | 'appearance' | 'vision' | 'data' | 'about'>('accounting');
  const [ledgerTab, setLedgerTab] = useState<'entries' | 'events'>('entries');
  const [reportTab, setReportTab] = useState<ReportTab>('income');
  useEffect(() => { void reload(); return () => { generation.current++; }; }, [reload]);
  useEffect(() => {
    if (!desktop) { setTodos(null); return; }
    let cancelled = false;
    api<TodoView>('todos')
      .then(result => { if (!cancelled) setTodos(result); })
      .catch(() => { if (!cancelled) setTodos(null); });
    return () => { cancelled = true; };
  }, [accountId, data]);
  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    api<OnboardingStatus>('onboarding_status')
      .then(status => {
        if (cancelled) return;
        setOnboarding(status);
        setOnboardingOpen(status.needed);
      })
      .catch(() => { /* older builds have no guide; the app still loads */ });
    return () => { cancelled = true; };
  }, []);
  useEffect(() => {
    if (!desktop || page !== 'reports' || reportScope !== 'all') return;
    let cancelled = false;
    setAllReportsBusy(true);
    setAllReportsError('');
    api<AllAccountsReports>('all_accounts_reports')
      .then(result => { if (!cancelled) setAllReports(result); })
      .catch(failure => {
        if (!cancelled) {
          setAllReports(null);
          setAllReportsError(String(failure));
        }
      })
      .finally(() => { if (!cancelled) setAllReportsBusy(false); });
    return () => { cancelled = true; };
  }, [page, reportScope, data]);
  useEffect(() => { if (page === 'overview') void loadOverview(); }, [page, data, accounts, loadOverview]);
  useEffect(() => { if (page === 'holdings') void loadHoldings(); }, [page, data, accounts, loadHoldings]);
  useEffect(() => {
    if (!desktop) { setNotes({}); return; }
    let cancelled = false;
    api<CampaignNote[]>('campaign_notes', { accountId })
      .then(list => {
        if (cancelled) return;
        setNotes(Object.fromEntries(list.map(note => [note.campaignId, note])));
      })
      .catch(() => { if (!cancelled) setNotes({}); });
    return () => { cancelled = true; };
  }, [accountId, data]);
  useEffect(() => {
    if (!desktop) return;
    let cancelled = false;
    api<Account[]>('list_accounts').then(list => {
      if (cancelled) return;
      setAccounts(list);
      const active = list.filter(account => !account.archivedAt);
      if (active.length && !active.some(account => account.id === accountId)) {
        try { localStorage.setItem(ACCOUNT_KEY, active[0].id); } catch { /* storage unavailable in preview */ }
        setAccountId(active[0].id);
      }
    }).catch(failure => { if (!cancelled) setError(`账户列表读取失败：${failure}`); });
    return () => { cancelled = true; };
    // The stored account is only validated once; later switches are user driven.
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!selected || !desktop || !data) return;
    const current = ++detailGeneration.current; setDetail(null);
    api<Detail>('campaign_detail', { campaignId: selected, accountId }).then(result => { if (current === detailGeneration.current) setDetail(result); }).catch(failure => { if (current === detailGeneration.current) setError(String(failure)); });
    return () => { detailGeneration.current++; };
  }, [selected, data, accountId]);
  const startEntry = useCallback((prefill?: Partial<NewEvent>, options?: { roll?: boolean; next?: Partial<NextLeg> }) => {
    setEditingId(null); setInitial(prefill); setInitialRoll(Boolean(options?.roll)); setInitialNext(options?.next); setEntryKey(key => key + 1); setPage('entry');
  }, []);
  function editEvent(event: EventRow) {
    setEditingId(event.id);
    setInitial({
      date: event.date,
      kind: event.kind,
      symbol: event.symbol,
      qty: event.qty,
      price: event.price,
      fees: event.fees,
      amount: event.amount,
      expiry: event.expiry ?? '',
      strike: event.strike ?? 0,
      right: event.right ?? 'P',
      multiplier: event.multiplier ?? 100,
      splitNumerator: event.splitNumerator ?? 2,
      splitDenominator: event.splitDenominator ?? 1,
      splitCashInLieu: event.splitCashInLieu ?? undefined,
      note: event.note,
    });
    setEntryKey(key => key + 1);
    setPage('entry');
  }
  function cancelEdit() { setEditingId(null); setInitial(undefined); setPage('ledger'); setLedgerTab('events'); }
  function editSaved(message: string) { saved(message); setEditingId(null); setInitial(undefined); setPage('ledger'); setLedgerTab('events'); }
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === 'k') {
        event.preventDefault();
        setSearchOpen(true);
      } else if (key === 'n') {
        event.preventDefault();
        startEntry();
      } else if (key === ',') {
        event.preventDefault();
        setPage('settings');
      } else if (key === 'r') {
        if (!desktop) return;
        event.preventDefault();
        if (!busy) void reload();
      } else if (key === 'i' && event.shiftKey) {
        event.preventDefault();
        setPage('import');
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [startEntry, reload, busy]);
  const menuCommand = useRef<(command: AppCommand) => void>(() => {});
  menuCommand.current = command => {
    switch (command) {
      case 'new-trade': startEntry(); break;
      case 'search': setSearchOpen(true); break;
      case 'settings': setPage('settings'); break;
      case 'import': setPage('import'); break;
      case 'refresh': if (desktop && !busy) void reload(); break;
      case 'market': setPage('market'); break;
      case 'toggle-sidebar': window.dispatchEvent(new Event('wheel:toggle-sidebar')); break;
    }
  };
  useEffect(() => { void installAppMenu(command => menuCommand.current(command)); }, []);
  useEffect(() => { if (!notice) return; const timer = setTimeout(() => setNotice(''), 6000); return () => clearTimeout(timer); }, [notice]);
  function openCampaign(id: string) { setSelected(id); setPage('detail'); }
  function openCostScan(campaignId?: string) { setScanCampaign(campaignId ?? null); setPage('cost'); }
  function actOnTodo(item: InsightItem) {
    if (item.accountId !== accountId) {
      try { localStorage.setItem(ACCOUNT_KEY, item.accountId); } catch { /* storage unavailable in preview */ }
      setAccountId(item.accountId);
    }
    const prefill: Partial<NewEvent> = {
      symbol: item.symbol,
      qty: item.qty ?? 1,
      expiry: item.expiry ?? '',
      strike: item.strike ?? 0,
      right: item.right ?? 'P',
      multiplier: item.multiplier ?? 100,
    };
    switch (item.action) {
      case 'expire':
        startEntry({ ...prefill, kind: 'option_expire', date: item.expiry ?? today() });
        break;
      case 'close':
        startEntry({ ...prefill, kind: 'option_close', date: today() });
        break;
      case 'roll':
        startEntry({ ...prefill, kind: 'option_close', date: today() }, { roll: true });
        break;
      case 'cost':
        openCostScan(item.campaignId ?? undefined);
        break;
      case 'cash':
        setReconcileOpen(true);
        break;
    }
  }
  function openHolding(targetAccount: string, campaignId: string) {
    if (targetAccount !== accountId) {
      try { localStorage.setItem(ACCOUNT_KEY, targetAccount); } catch { /* storage unavailable in preview */ }
      setAccountId(targetAccount);
    }
    setSelected(campaignId); setPage('detail');
  }
  function navigate(next: string) {
    if (next === 'scan') { setPage('cost'); return; }
    if (next === 'entry') { startEntry(); return; }
    setPage(next as Page);
  }
  function switchAccount(id: string) {
    if (id === accountId) return;
    try { localStorage.setItem(ACCOUNT_KEY, id); } catch { /* storage unavailable in preview */ }
    setAccountId(id); setSelected(null); setDetail(null);
    if (page === 'detail') setPage('dashboard');
  }
  const currentAccount = accounts.find(account => account.id === accountId) ?? null;
  const activeAccounts = accounts.filter(account => !account.archivedAt);
  function saved(message: string) { setNotice(message); void reload(); }
  async function saveNote(campaignId: string, text: string) {
    const saved = await api<CampaignNote | null>('set_campaign_note', { accountId, campaignId, note: text });
    setNotes(current => {
      const next = { ...current };
      if (saved) next[campaignId] = saved;
      else delete next[campaignId];
      return next;
    });
    setNotice(saved ? '战役笔记已保存。' : '战役笔记已清空。');
  }
  async function settingsSaved(result: AccountingSettings) {
    generation.current++; detailGeneration.current++;
    setData(null); setLedger(null); setIncome(null); setPositions([]); setEvents([]); setPrices([]); setDetail(null); setUnavailable(true); setSettings(result); setNotice('');
    const refreshed = await reload();
    setNotice(refreshed ? '成本设置已保存，历史成本已重新计算。' : '成本设置已保存。账本尚未刷新，请重试读取。');
  }
  function preferencesSaved(result: AccountingSettings) {
    setSettings(result);
    setNotice('偏好设置已保存。');
  }
  async function deleteEvent() {
    if (!pendingDelete || deleting) return; setDeleting(true);
    try { await api<boolean>('delete_event', { eventId: pendingDelete }); setPendingDelete(null); saved('交易已撤销。原始记录保留在数据库中，当前界面与导出不再展示。'); }
    catch (failure) { setError(String(failure)); } finally { setDeleting(false); }
  }
  const campaigns = (data?.campaigns ?? [])
    .filter(campaign => (archive || campaign.status === 'active') && campaign.symbol.includes(symbol.trim().toUpperCase()))
    .sort((left, right) => {
      if (campaignSort === 'urgency') {
        const rank = (campaign: Campaign) => campaign.status === 'active' ? 0 : 1;
        return rank(left) - rank(right)
          || campaignExpiry(left).localeCompare(campaignExpiry(right))
          || left.symbol.localeCompare(right.symbol);
      }
      if (campaignSort === 'expiry') {
        return campaignExpiry(left).localeCompare(campaignExpiry(right)) || left.symbol.localeCompare(right.symbol);
      }
      if (campaignSort === 'pnl') {
        return campaignPnl(right) - campaignPnl(left) || left.symbol.localeCompare(right.symbol);
      }
      return 0;
    });
  const navPage = Object.entries(SECTION_PAGES).find(([, pages]) => pages.includes(page))?.[0] ?? page;
  const leadDays = settings?.reminderLeadDays ?? 7;
  const reminders = reminderPositions(positions, leadDays);
  const overdueReminders = reminders.filter(position => position.daysLeft < 0).length;
  const pricedOptions = positions.filter(position => position.unrealizedPnl != null);
  const optionPnl = pricedOptions.reduce((total, position) => total + (position.unrealizedPnl ?? 0), 0);
  const optionCredit = pricedOptions.reduce((total, position) => total + position.avgCredit * position.multiplier * position.openQty, 0);
  const optionPnlPct = optionCredit > 0 ? optionPnl / optionCredit : null;
  const optionChainAt = positions.reduce<string | null>((latest, position) => {
    if (!position.chainFetchedAt) return latest;
    return !latest || position.chainFetchedAt > latest ? position.chainFetchedAt : latest;
  }, null);
  const asOf = data?.asOf ?? today();
  const title = page === 'detail'
    ? detail?.campaign.symbol ?? '战役详情'
    : page === 'entry' && editingId ? '修改交易' : PAGE_TITLES[page];
  const reportScopeControl = (
    <div className="flex items-center gap-2">
      <span className="text-xs text-muted-foreground">范围</span>
      <ViewSwitch
        label="报告范围"
        value={reportScope}
        onChange={setReportScope}
        options={[{ value: 'account', label: '当前账户' }, { value: 'all', label: '全部账户' }]}
      />
    </div>
  );
  return (
    <UpdateProvider>
      <ToastProvider position="bottom-right">
        <SidebarProvider>
          <SidebarCommandBridge />
          <AppSidebar
            navigation={navigation}
            page={navPage}
            onNavigate={navigate}
            reminderCount={reminders.length}
            overdueReminders={overdueReminders}
            todoCount={todos?.items.length ?? 0}
            urgentTodos={todos?.items.filter(item => item.severity === 'urgent').length ?? 0}
            desktop={desktop}
            accounts={activeAccounts}
            accountId={accountId}
            currentAccount={currentAccount}
            busy={busy}
            onSwitchAccount={switchAccount}
            showSettings={!desktop || !isMacOS}
          />
          <SidebarInset>
            <header
              data-tauri-drag-region
              className={cn(
                'sticky top-0 z-20 flex h-12 shrink-0 items-center gap-2 border-b bg-background/80 px-3 backdrop-blur-xl transition-colors md:px-5',
                scrolled ? 'border-border/70' : 'border-transparent',
              )}
            >
              <SidebarTrigger className="-ms-1" />
              <Separator orientation="vertical" className="!h-4" />
              <div data-tauri-drag-region className="min-w-0 flex-1">
                <h1 data-tauri-drag-region className="truncate text-[15px] font-semibold leading-tight tracking-[-0.01em]">{title}</h1>
                <p data-tauri-drag-region className="num truncate text-[11px] leading-tight text-muted-foreground">{asOf} · {currentAccount?.name ?? '默认账户'} · 美东交易日</p>
              </div>
              <div className="flex items-center gap-1">
                <Button aria-label="全局搜索" title={`全局搜索（${modShortcut('K')}）`} variant="ghost" size="icon-sm" onClick={() => setSearchOpen(true)}>
                  <Search />
                </Button>
                <Button aria-label="行情" title="行情" variant="ghost" size="icon-sm" onClick={() => setPage('market')}>
                  <Activity />
                </Button>
                <Button aria-label="导入" title={isMacOS ? '导入（⇧⌘I）' : '导入（Ctrl+Shift+I）'} variant="ghost" size="icon-sm" onClick={() => setPage('import')}>
                  <Upload />
                </Button>
                <Button aria-label="刷新账本" title={`刷新账本（${modShortcut('R')}）`} variant="ghost" size="icon-sm" disabled={busy || !desktop} onClick={() => void reload()}>
                  <RefreshCw className={busy ? 'animate-spin' : undefined} />
                </Button>
                {page !== 'entry' && (
                  <>
                    <Separator orientation="vertical" className="mx-1.5 !h-4" />
                    <Button size="sm" onClick={() => startEntry()}>
                      <Plus />
                      记一笔
                    </Button>
                  </>
                )}
              </div>
            </header>
            <nav aria-label="主导航" className="flex gap-1 overflow-x-auto border-b bg-background/85 px-2 py-1.5 md:hidden">
              {navigation.flatMap(group => group.items).map(item => (
                <Button
                  key={item.id}
                  size="xs"
                  variant={navPage === item.id ? 'secondary' : 'ghost'}
                  className="shrink-0"
                  onClick={() => navigate(item.id)}
                  aria-current={navPage === item.id ? 'page' : undefined}
                >
                  {item.label}
                </Button>
              ))}
              <Button size="xs" variant={page === 'settings' ? 'secondary' : 'ghost'} className="shrink-0" onClick={() => navigate('settings')} aria-current={page === 'settings' ? 'page' : undefined}>设置</Button>
            </nav>
            <div className="flex flex-1 flex-col gap-4 p-3 md:p-6">
              {!desktop && (
                <Alert>
                  <AlertDescription>浏览器仅预览界面。请启动桌面应用使用本地 SQLite 账本。</AlertDescription>
                </Alert>
              )}
              <Updater />
              {error && (
                <Alert variant="error" className="alert error">
                  <AlertDescription className="flex flex-col items-start gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between sm:gap-3">
                    <span>{error}</span>
                    <Button size="xs" variant="outline" className="shrink-0" onClick={() => setError('')}>关闭</Button>
                  </AlertDescription>
                </Alert>
              )}
              {notice && (
                <Alert variant="success" role="status" className="alert success">
                  <AlertDescription>{notice}</AlertDescription>
                </Alert>
              )}
              {restoreStatus?.pending && (
                <Alert variant="error" className="alert error">
                  <AlertDescription>
                    已安排从 {restoreStatus.pending.backupFile} 恢复账本，将在下次启动时替换当前数据库。请完全退出并重新启动应用；在重启前账本只读。安全快照：{restoreStatus.pending.safetyFile}
                  </AlertDescription>
                </Alert>
              )}
              {restoreStatus?.lastResult && !restoreStatus.lastResult.ok && (
                <Alert variant="warning" role="status">
                  <AlertDescription>上次恢复失败：{restoreStatus.lastResult.message} 当前数据库未被替换。</AlertDescription>
                </Alert>
              )}
              {busy && !data && <p role="status" className="text-sm text-muted-foreground">正在读取本地账本…</p>}
              {unavailable && !busy && (
                <Alert variant="warning" role="status">
                  <AlertDescription className="flex flex-col items-start gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between sm:gap-3">
                    <span>账本尚未刷新，财务数据暂不可用。</span>
                    <Button size="xs" variant="outline" className="shrink-0" onClick={() => void reload()}>重试读取账本</Button>
                  </AlertDescription>
                </Alert>
              )}
              {['dashboard', 'positions', 'detail'].includes(page) && !!activeSymbols.length && (
                <p className="market-note -mt-2 text-xs text-muted-foreground">
                  {market.busy ? '正在更新标的参考价…' : market.error ? '行情更新失败，当前显示已保存的报价。' : '标的参考价使用已保存报价，可能延迟。'}
                  {' '}
                  <Button variant="link" size="xs" className="h-auto p-0 text-xs" onClick={() => setPage('market')}>查看行情与报价时间</Button>
                </p>
              )}

              {(page === 'overview' || page === 'holdings') && !unavailable && (
                <>
                  <ViewSwitch
                    label="总览视图"
                    value={page as 'overview' | 'holdings'}
                    onChange={value => setPage(value)}
                    options={[{ value: 'overview', label: '账户总览' }, { value: 'holdings', label: '跨账户持仓' }]}
                  />
                  {page === 'overview' && (
                    <>
                      {!desktop && <p className="text-sm text-muted-foreground">浏览器预览不读取本地账本，请在桌面应用查看账户总览。</p>}
                      {overviewError && (
                        <Alert variant="error">
                          <AlertDescription className="flex flex-col items-start gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between sm:gap-3">
                            <span>账户总览读取失败：{overviewError}</span>
                            <Button size="xs" variant="outline" className="shrink-0" onClick={() => void loadOverview()}>重试</Button>
                          </AlertDescription>
                        </Alert>
                      )}
                      {!overview && overviewBusy && <p role="status" className="text-sm text-muted-foreground">正在读取账户总览…</p>}
                      {overview && <AccountsOverview overview={overview} onOpenAccount={id => { if (id !== accountId) switchAccount(id); setPage('dashboard'); }} />}
                    </>
                  )}
                  {page === 'holdings' && (
                    <>
                      {!desktop && <p className="text-sm text-muted-foreground">浏览器预览不读取本地账本，请在桌面应用查看跨账户持仓。</p>}
                      {holdingsError && (
                        <Alert variant="error">
                          <AlertDescription className="flex flex-col items-start gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between sm:gap-3">
                            <span>跨账户持仓读取失败：{holdingsError}</span>
                            <Button size="xs" variant="outline" className="shrink-0" onClick={() => void loadHoldings()}>重试</Button>
                          </AlertDescription>
                        </Alert>
                      )}
                      {!holdings && holdingsBusy && <p role="status" className="text-sm text-muted-foreground">正在读取跨账户持仓…</p>}
                      {holdings && <AllHoldingsPage view={holdings} onOpenHolding={openHolding} onRefresh={loadHoldings} />}
                    </>
                  )}
                </>
              )}

              {page === 'dashboard' && !unavailable && (
                <>
                  {overdueCount > 0 && (
                    <Alert variant="error" role="alert">
                      <AlertDescription className="flex flex-col items-start gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between sm:gap-3">
                        <span className="flex items-center gap-2">
                          <TriangleAlert className="size-4" />
                          {overdueCount} 个合约已过到期日，请核对后标记作废或指派。
                        </span>
                        <Button size="xs" variant="outline" className="shrink-0" onClick={() => setPage('expiry')}>去处理</Button>
                      </AlertDescription>
                    </Alert>
                  )}
                  <section className="space-y-4">
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <h2 className="font-heading text-base font-semibold">
                        我的战役 <span className="count text-sm font-normal text-muted-foreground">{campaigns.length}</span>
                      </h2>
                      <div className="flex flex-wrap items-center gap-3">
                        <Input aria-label="筛选标的" placeholder="搜索标的…" className="w-56 shrink-0" value={symbol} onChange={e => setSymbol(e.target.value)} />
                        <label className="flex shrink-0 items-center gap-2 text-sm text-muted-foreground">
                          <span className="shrink-0">排序</span>
                          <NativeSelect aria-label="战役排序" className="w-28 shrink-0" value={campaignSort} onChange={event => setCampaignSort(event.target.value as CampaignSort)}>
                            <option value="default">默认</option>
                            <option value="urgency">紧急度</option>
                            <option value="pnl">盈亏</option>
                            <option value="expiry">到期</option>
                          </NativeSelect>
                        </label>
                        <label className="flex shrink-0 items-center gap-2 text-sm text-muted-foreground">
                          <Checkbox checked={archive} onCheckedChange={value => setArchive(Boolean(value))} />
                          显示已结束
                        </label>
                      </div>
                    </div>
                    <div className="grid gap-4">
                      {campaigns.map(campaign => (
                        <CampaignCard key={campaign.id} campaign={campaign} quote={latestPrice(prices, campaign.symbol)} note={notes[campaign.id]?.note} onOpen={() => openCampaign(campaign.id)} />
                      ))}
                    </div>
                    {!campaigns.length && (
                      <Empty className="rounded-lg border border-dashed">
                        <EmptyHeader>
                          <EmptyMedia variant="icon"><Layers /></EmptyMedia>
                          <EmptyTitle>{data?.campaigns.length ? '没有符合条件的战役' : '从第一笔交易开始'}</EmptyTitle>
                          <EmptyDescription>记录一次卖 Put 或股票买入，自动追踪这一轮的成本和收租。</EmptyDescription>
                        </EmptyHeader>
                        <Button onClick={() => startEntry()}>记录第一笔交易</Button>
                      </Empty>
                    )}
                  </section>
                  <Footnote>
                    A 纯股票成本 · B 扣除已落袋净权利金 · C′ 再扣除未平仓净权利金。
                    {settings?.includeDividendsInCost ? '当前分红计入 B/C′ 成本。' : '当前分红不摊薄成本。'}
                  </Footnote>
                  <SummaryStrip data={data} />
                  {data && <AccountCashPanel summary={data.summary} onEntry={kind => startEntry({ kind })} onReconcile={() => setReconcileOpen(true)} />}
                  <TodoCard todos={todos} onAction={actOnTodo} onOpenExpiry={() => setPage('expiry')} />
                  <ReminderCard positions={positions} leadDays={leadDays} onOpenExpiry={() => setPage('expiry')} onOpenCalendar={() => setPage('calendar')} onOpenCampaign={openCampaign} />
                </>
              )}

              {(page === 'ledger' || page === 'audit') && (
                <>
                  <ViewSwitch
                    label="台账分类"
                    value={page === 'audit' ? 'audit' : ledgerTab}
                    onChange={value => {
                      if (value === 'audit') { setPage('audit'); return; }
                      setPage('ledger');
                      setLedgerTab(value);
                    }}
                    options={[{ value: 'entries', label: '收租明细' }, { value: 'events', label: '交易记录' }, { value: 'audit', label: '审计日志' }]}
                  />
                  {page === 'ledger' && !unavailable && (ledgerTab === 'entries'
                    ? <LedgerTable entries={ledger?.entries ?? []} openCampaign={openCampaign} />
                    : <EventLog events={events} onUndo={setPendingDelete} onEdit={editEvent} />)}
                  {page === 'audit' && <AuditLogPage accountId={accountId} />}
                </>
              )}
              {(page === 'cost' || page === 'watchlist') && !unavailable && (
                <>
                  <ViewSwitch
                    label="扫描类型"
                    value={page as 'cost' | 'watchlist'}
                    onChange={value => setPage(value)}
                    options={[{ value: 'cost', label: '降本扫描' }, { value: 'watchlist', label: '新开仓扫描' }]}
                  />
                  {page === 'cost' && (
                    <CostReduction accountId={accountId} campaigns={data?.campaigns ?? []} positions={positions} initialCampaignId={scanCampaign} cashTracked={data?.summary.cashTracked ?? false} onEntry={prefill => startEntry(prefill)} />
                  )}
                  {page === 'watchlist' && (
                    <WatchlistScan accountId={accountId} onEntry={prefill => startEntry(prefill)} />
                  )}
                </>
              )}
              {page === 'entry' && (
                <EntryForm key={entryKey} initial={initial} initialRoll={initialRoll} initialNext={initialNext} eventId={editingId ?? undefined} onCancel={editingId ? cancelEdit : undefined} positions={positions} campaigns={data?.campaigns ?? []} includeDividendsInCost={settings?.includeDividendsInCost ?? false} accountId={accountId} onSaved={editingId ? editSaved : saved} onDone={target => { setPage(target); if (target === 'ledger') setLedgerTab('events'); }} />
              )}
              {page === 'import' && (
                <ImportWizard accountId={accountId} onCommitted={saved} onOpenVisionSettings={() => { setSettingsTab('vision'); setPage('settings'); }} />
              )}
              {(page === 'expiry' || page === 'calendar') && !unavailable && (
                <>
                  <ViewSwitch
                    label="到期视图"
                    value={page as 'expiry' | 'calendar'}
                    onChange={value => setPage(value)}
                    options={[{ value: 'expiry', label: '到期处理' }, { value: 'calendar', label: '到期日历' }]}
                  />
                  {page === 'expiry' && (
                    <ExpiryCenter positions={positions} leadDays={leadDays} asOf={asOf} accountId={accountId} onEntry={initial => startEntry(initial)} onSettled={saved} onOpenCampaign={openCampaign} onOpenCalendar={() => setPage('calendar')} />
                  )}
                  {page === 'calendar' && (
                    <ExpiryCalendar asOf={asOf} positions={positions} onOpenCampaign={openCampaign} />
                  )}
                </>
              )}

              {page === 'reports' && !unavailable && (
                <>
                  <ViewSwitch
                    label="报告分类"
                    value={reportTab}
                    onChange={setReportTab}
                    options={[{ value: 'income', label: '收租月报' }, { value: 'annual', label: '年度报表' }, { value: 'compare', label: '战役对比' }]}
                  />
                  {reportScope === 'all' && allReportsError && (
                    <Alert variant="error">
                      <AlertDescription>全部账户汇总读取失败：{allReportsError}</AlertDescription>
                    </Alert>
                  )}
                  {reportScope === 'all' && allReportsBusy && <p role="status" className="text-sm text-muted-foreground">正在汇总全部账户的已实现收益…</p>}
                  {reportTab === 'income' && (
                    <MonthlyIncomeReport
                      report={reportScope === 'all' ? allReports?.monthly ?? null : income}
                      accounts={reportScope === 'all' ? allReports?.accounts : undefined}
                      scope={reportScope}
                      scopeControl={reportScopeControl}
                    />
                  )}
                  {reportTab === 'annual' && (
                    <AnnualReportPage
                      report={reportScope === 'all' ? allReports?.annual ?? null : annual}
                      accounts={reportScope === 'all' ? allReports?.accounts : undefined}
                      scope={reportScope}
                      scopeControl={reportScopeControl}
                    />
                  )}
                  {reportTab === 'compare' && <CampaignCompare campaigns={data?.campaigns ?? []} entries={ledger?.entries ?? []} asOf={asOf} />}
                </>
              )}

              {page === 'positions' && !unavailable && (
                <>
                  <section className="space-y-2">
                    <h2 className="font-heading text-base font-semibold">股票持仓</h2>
                    <div className="overflow-hidden rounded-lg border bg-card">
                      <Table>
                        <TableHeader>
                          <TableRow>
                            <TableHead>标的</TableHead>
                            <TableHead className="text-right">股数</TableHead>
                            <TableHead className="text-right">纯股票成本 / 股</TableHead>
                            <TableHead className="text-right">有效成本 / 股</TableHead>
                            <TableHead className="text-right">标的参考价</TableHead>
                            <TableHead>操作</TableHead>
                          </TableRow>
                        </TableHeader>
                        <TableBody>
                          {data?.campaigns.filter(campaign => campaign.shares > 0).map(campaign => (
                            <TableRow key={campaign.id}>
                              <TableCell>
                                <Button variant="link" size="sm" className="h-auto p-0 font-medium" onClick={() => openCampaign(campaign.id)}>{campaign.symbol}</Button>
                              </TableCell>
                              <TableCell className="num text-right">{campaign.shares}</TableCell>
                              <TableCell className="num text-right">{money(campaign.costA)}</TableCell>
                              <TableCell className="num text-right">{money(campaign.costB)}</TableCell>
                              <TableCell className="num text-right">{money(campaign.price)}</TableCell>
                              <TableCell>
                                <Button variant="outline" size="xs" onClick={() => startEntry({ symbol: campaign.symbol, kind: 'shares_sell', qty: campaign.shares })}>卖出</Button>
                              </TableCell>
                            </TableRow>
                          ))}
                        </TableBody>
                      </Table>
                    </div>
                    {!data?.campaigns.some(campaign => campaign.shares > 0) && <p className="text-sm text-muted-foreground">暂无股票持仓。</p>}
                  </section>
                  <section className="space-y-2">
                    <div className="flex items-center justify-between gap-3">
                      <h2 className="font-heading text-base font-semibold">未平仓期权</h2>
                      <span className="text-xs text-muted-foreground">按到期日排序</span>
                    </div>
                    <div className="option-pnl-summary flex flex-wrap items-center gap-x-6 gap-y-2 rounded-xl border bg-muted/30 px-4 py-3">
                      <div className="grid gap-0.5">
                        <span className="text-xs text-muted-foreground">期权浮动盈亏</span>
                        <strong className={`num text-lg font-semibold ${pnlTone(pricedOptions.length ? optionPnl : null)}`}>
                          {pricedOptions.length ? pnlLabel(optionPnl) : '—'}
                        </strong>
                      </div>
                      <div className="grid gap-0.5">
                        <span className="text-xs text-muted-foreground">收益率</span>
                        <strong className="num text-lg font-semibold">{percent(optionPnlPct)}</strong>
                      </div>
                      <span className="text-xs text-muted-foreground">
                        {pricedOptions.length}/{positions.length} 个合约有报价
                        {optionChainAt ? ` · 行情 ${chainTime(optionChainAt)}` : ' · 尚无期权链行情'}
                      </span>
                      <Button className="ms-auto" variant="outline" size="sm" disabled={optionQuotes.busy} onClick={() => void optionQuotes.refresh()}>
                        <RefreshCw className={optionQuotes.busy ? 'animate-spin' : ''} />
                        {optionQuotes.busy ? `更新中 ${optionQuotes.progress.done}/${optionQuotes.progress.total}` : '更新期权行情'}
                      </Button>
                    </div>
                    {optionQuotes.errors.length > 0 && (
                      <Alert variant="warning" role="status">
                        <AlertDescription>期权行情更新失败：{optionQuotes.errors.join('；')}</AlertDescription>
                      </Alert>
                    )}
                    {positions.length > pricedOptions.length && (
                      <Alert variant="warning" role="status">
                        <AlertDescription>
                          有 {positions.length - pricedOptions.length} 个合约尚无可用期权报价，未计入期权浮动盈亏。可点「更新期权行情」重试；已到期或到期日超出期权链抓取范围（约 3 年）的合约无法自动取价，请手工处理或导入行情。
                        </AlertDescription>
                      </Alert>
                    )}
                    <div className="overflow-hidden rounded-lg border bg-card">
                      <Table>
                        <TableHeader>
                          <TableRow>
                            <TableHead>合约</TableHead>
                            <TableHead className="text-right">手数</TableHead>
                            <TableHead className="text-right">每股净权利金</TableHead>
                            <TableHead className="text-right">现价</TableHead>
                            <TableHead className="text-right">浮动盈亏</TableHead>
                            <TableHead className="text-right">盈亏率</TableHead>
                            <TableHead>到期 / 剩余</TableHead>
                            <TableHead>了结合约</TableHead>
                          </TableRow>
                        </TableHeader>
                        <TableBody>
                          {positions.map(position => (
                            <TableRow key={position.contract}>
                              <TableCell>
                                <strong className="block font-medium">{position.contract}</strong>
                                <small className="block text-xs text-muted-foreground">{position.multiplier} 股/手</small>
                              </TableCell>
                              <TableCell className="num text-right">{position.openQty}</TableCell>
                              <TableCell className="num text-right">{money(position.avgCredit)}</TableCell>
                              <TableCell className="num text-right">
                                {money(position.mark)}
                                <small className="block text-xs text-muted-foreground">{chainStatusLabel[position.chainStatus] ?? position.chainStatus}</small>
                              </TableCell>
                              <TableCell className={`num text-right ${pnlTone(position.unrealizedPnl)}`}>
                                {pnlLabel(position.unrealizedPnl)}
                                {position.closeCost != null && <small className="block text-xs text-muted-foreground">平仓 {money(position.closeCost)}</small>}
                              </TableCell>
                              <TableCell className={`num text-right ${pnlTone(position.unrealizedPnl)}`}>
                                {percent(position.unrealizedPct)}
                                {position.collateralReturnPct != null && <small className="block text-xs text-muted-foreground">保证金 {percent(position.collateralReturnPct)}</small>}
                              </TableCell>
                              <TableCell>
                                <span className="block">{position.expiry}</span>
                                <small className={position.daysLeft < 0 ? 'text-destructive-foreground' : position.daysLeft <= 7 ? 'text-warning-foreground' : 'text-muted-foreground'}>
                                  {position.daysLeft < 0 ? `已过期 ${-position.daysLeft} 天` : `${position.daysLeft} 天`}
                                </small>
                              </TableCell>
                              <TableCell>
                                <div className="flex flex-wrap gap-1.5">
                                  {['option_close', 'option_expire', 'option_assign'].map(kind => (
                                    <Button key={kind} variant="outline" size="xs" onClick={() => startEntry({ kind, date: kind === 'option_expire' ? position.expiry : today(), symbol: position.symbol, qty: position.openQty, expiry: position.expiry, strike: position.strike, right: position.right, multiplier: position.multiplier })}>
                                      {labels[kind]}
                                    </Button>
                                  ))}
                                  <Button variant="outline" size="xs" onClick={() => startEntry({ kind: 'option_close', date: today(), symbol: position.symbol, qty: position.openQty, expiry: position.expiry, strike: position.strike, right: position.right, multiplier: position.multiplier }, { roll: true })}>
                                    滚动
                                  </Button>
                                </div>
                              </TableCell>
                            </TableRow>
                          ))}
                        </TableBody>
                      </Table>
                    </div>
                    {!positions.length && <p className="text-sm text-muted-foreground">暂无未平仓期权。</p>}
                  </section>
                </>
              )}

              {page === 'detail' && !unavailable && (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <Button variant="ghost" size="sm" onClick={() => setPage('dashboard')}><ArrowLeft />返回仪表盘</Button>
                    {detail && <Button onClick={() => openCostScan(detail.campaign.id)}>查看降本方案</Button>}
                  </div>
                  {detail ? (
                    <>
                      <CampaignCard campaign={detail.campaign} quote={latestPrice(prices, detail.campaign.symbol)} note={notes[detail.campaign.id]?.note} variant="panel" />
                      <CampaignNotes note={notes[detail.campaign.id]} onSave={text => saveNote(detail.campaign.id, text)} />
                      <CostChart points={detail.campaign.costPoints} prices={prices.filter(price => price.symbol === detail.campaign.symbol)} symbol={detail.campaign.symbol} callStrike={detail.positions.filter(position => position.right === 'C').sort((left, right) => left.expiry.localeCompare(right.expiry))[0]?.strike} />
                      <CallAssignmentScenarios scenarios={detail.callScenarios} />
                      <CampaignTimeline key={detail.campaign.id} events={detail.events} campaignStatus={detail.campaign.status} onUndo={setPendingDelete} />
                      <LedgerTable entries={detail.entries} openCampaign={openCampaign} />
                      <section className="space-y-2">
                        <h2 className="font-heading text-base font-semibold">股票批次</h2>
                        <div className="overflow-hidden rounded-lg border bg-card">
                          <Table>
                            <TableHeader>
                              <TableRow>
                                <TableHead>买入日期</TableHead>
                                <TableHead>初始股数</TableHead>
                                <TableHead>剩余股数</TableHead>
                                <TableHead>原始每股成本</TableHead>
                              </TableRow>
                            </TableHeader>
                            <TableBody>
                              {detail.lots.map(lot => (
                                <TableRow key={lot.id}>
                                  <TableCell>{lot.openedAt}</TableCell>
                                  <TableCell className="num">{lot.qty}</TableCell>
                                  <TableCell className="num">{lot.remainingQty}</TableCell>
                                  <TableCell className="num">{money(lot.costPerShare)}</TableCell>
                                </TableRow>
                              ))}
                            </TableBody>
                          </Table>
                        </div>
                      </section>
                    </>
                  ) : (
                    !error && <p role="status" className="text-sm text-muted-foreground">正在加载战役…</p>
                  )}
                </>
              )}

              {page === 'market' && (
                <MarketPage prices={prices} symbols={activeSymbols} market={market} onSaved={saved} onEntry={symbol => startEntry({ symbol })} />
              )}

              {page === 'settings' && (
                <>
                  <ViewSwitch
                    label="设置分类"
                    value={settingsTab}
                    onChange={setSettingsTab}
                    options={[
                      { value: 'accounting', label: '成本口径' },
                      { value: 'accounts', label: '账户' },
                      { value: 'reminders', label: '到期提醒' },
                      { value: 'appearance', label: '外观' },
                      { value: 'vision', label: 'AI 识别' },
                      { value: 'data', label: '备份与维护' },
                      { value: 'about', label: '关于与更新' },
                    ]}
                  />
                  {settingsTab === 'accounting' && <AccountingPreferences settings={settings} onSaved={settingsSaved} />}
                  {settingsTab === 'accounts' && <AccountsPanel accounts={accounts} currentId={accountId} onSwitch={switchAccount} onAccounts={setAccounts} onNotice={setNotice} onError={setError} />}
                  {settingsTab === 'reminders' && <ReminderPreferences settings={settings} onSaved={preferencesSaved} />}
                  {settingsTab === 'appearance' && <AppearanceSettings />}
                  {settingsTab === 'vision' && <VisionSettings />}
                  {settingsTab === 'data' && <SettingsData accountId={accountId} info={info} events={events} campaigns={data?.campaigns ?? []} entries={ledger?.entries ?? []} positions={positions} settings={settings} restoreStatus={restoreStatus} onRestoreStatus={setRestoreStatus} onNotice={setNotice} onError={setError} onPreferencesSaved={preferencesSaved} />}
                  {settingsTab === 'about' && <AboutPanel version={info?.version ?? null} />}
                </>
              )}
            </div>
          </SidebarInset>
        </SidebarProvider>

        <CommandPalette
          open={searchOpen}
          onOpenChange={setSearchOpen}
          campaigns={data?.campaigns ?? []}
          onOpenCampaign={openCampaign}
          onStartEntry={symbol => startEntry({ symbol })}
        />

        {desktop && (
          <OnboardingGuide
            open={onboardingOpen}
            accountId={accountId}
            accountName={currentAccount?.name ?? '默认账户'}
            onDeposited={() => reload()}
            onFinished={() => {
              setOnboardingOpen(false);
              setOnboarding(status => (status ? { ...status, needed: false } : status));
            }}
            onStartEntry={() => startEntry()}
            onOpenAccount={id => { switchAccount(id); setPage('dashboard'); }}
          />
        )}

        <AlertDialog open={!!pendingDelete} onOpenChange={open => { if (!open && !deleting) setPendingDelete(null); }}>
          <AlertDialogPopup>
            <AlertDialogHeader>
              <AlertDialogTitle>确认撤销这笔交易？</AlertDialogTitle>
              <AlertDialogDescription>
                这会重算持仓、成本和收租。如果后续交易依赖此记录，系统会拒绝撤销。原始记录不会被物理删除；撤销后不再出现在当前界面与导出中，但数据库仍保留审计行。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogClose render={<Button variant="outline" disabled={deleting}>取消</Button>} />
              <Button variant="destructive" disabled={deleting} onClick={() => void deleteEvent()}>
                {deleting ? '正在撤销…' : '确认撤销'}
              </Button>
            </AlertDialogFooter>
          </AlertDialogPopup>
        </AlertDialog>
        {reconcileOpen && data && <ReconcileModal accountId={accountId} summary={data.summary} onClose={() => setReconcileOpen(false)} />}
      </ToastProvider>
    </UpdateProvider>
  );
}

function clamp(value: number, low: number, high: number) { return Math.max(low, Math.min(high, value)); }

/** Segmented view switcher. Buttons (not Tabs) so keyboard automation and
 * `aria-pressed` assertions keep working against the coss styles. */
function ViewSwitch<T extends string>({ value, options, onChange, label }: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (value: T) => void;
  label: string;
}) {
  return (
    <div role="group" aria-label={label} className="inline-flex w-fit flex-wrap gap-0.5 rounded-lg border bg-muted/40 p-0.5">
      {options.map(option => (
        <Button
          key={option.value}
          size="sm"
          variant={option.value === value ? 'outline' : 'ghost'}
          aria-pressed={option.value === value}
          onClick={() => onChange(option.value)}
          className={option.value === value ? 'font-medium shadow-xs' : undefined}
        >
          {option.label}
        </Button>
      ))}
    </div>
  );
}

const WHEEL_STEPS = ['卖 Put', '指派', 'Covered Call', '结束'] as const;

function WheelCycle({ campaign: c }: { campaign: Campaign }) {
  const current = c.status === 'closed' ? 3 : c.shares > 0 ? 2 : 0;
  return (
    <ol className="mt-3 flex items-center" aria-label={`车轮周期：${WHEEL_STEPS[current]}`}>
      {WHEEL_STEPS.map((step, index) => {
        const done = c.status === 'closed' || index < current;
        const active = c.status !== 'closed' && index === current;
        return (
          <li
            key={step}
            aria-current={active ? 'step' : undefined}
            className={cn('flex items-center', index < WHEEL_STEPS.length - 1 && 'flex-1')}
          >
            <span
              aria-hidden="true"
              className={cn(
                'size-2 shrink-0 rounded-full',
                done ? 'bg-banked' : active ? 'bg-foreground ring-2 ring-foreground/15' : 'bg-muted-foreground/30',
              )}
            />
            <span
              className={cn(
                'ml-1.5 whitespace-nowrap text-[11px] leading-none',
                done ? 'text-banked' : active ? 'font-medium text-foreground' : 'text-muted-foreground/70',
              )}
            >
              {step}
            </span>
            {index < WHEEL_STEPS.length - 1 && (
              <span
                aria-hidden="true"
                className={cn('mx-2 h-px flex-1', index < current ? 'bg-banked/40' : 'bg-border')}
              />
            )}
          </li>
        );
      })}
    </ol>
  );
}

function CostRuler({ campaign: c }: { campaign: Campaign }) {
  if (c.costB == null || c.price == null) return null;
  const values = [c.costB, c.price, ...(c.costA != null ? [c.costA] : [])];
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = max - min || Math.max(1, Math.abs(max) * .1);
  const pad = span * .12;
  const lo = min - pad;
  const hi = max + pad;
  const position = (value: number) => clamp(((value - lo) / (hi - lo)) * 100, 0, 100);
  const cost = position(c.costB);
  const price = position(c.price);
  const plain = c.costA != null ? position(c.costA) : null;
  const gain = c.price >= c.costB;
  const left = Math.min(cost, price);
  const width = Math.abs(price - cost);
  const margin = c.safetyMargin;
  return (
    <div
      className="mt-4"
      role="img"
      aria-label={`成本线 ${money(c.costB)}，现价 ${money(c.price)}${margin != null ? `，距成本线 ${percent(margin)}` : ''}`}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-xs">
        <span className="min-w-0 truncate">
          <span className="text-muted-foreground">成本线 </span>
          <strong className="num font-medium">{money(c.costB)}</strong>
        </span>
        {margin != null && (
          <span
            className={cn(
              'num shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium',
              gain ? 'bg-banked/10 text-banked' : 'bg-destructive/10 text-destructive-foreground',
            )}
          >
            安全垫 {percent(margin)}
          </span>
        )}
        <span className="shrink-0 text-right">
          <span className="text-muted-foreground">现价 </span>
          <strong className="num font-medium">{money(c.price)}</strong>
        </span>
      </div>
      <div className="relative mt-2.5 h-7">
        <span className="absolute inset-x-0 top-3 h-1.5 rounded-full bg-muted" />
        <span
          className={cn('absolute top-3 h-1.5 rounded-full', gain ? 'bg-banked' : 'bg-destructive')}
          style={{ left: `${left}%`, width: `${Math.max(width, 0.75)}%` }}
        />
        {plain != null && (
          <span
            aria-hidden="true"
            className="absolute top-2 h-3 w-px bg-muted-foreground/50"
            style={{ left: `${plain}%` }}
          />
        )}
        <span
          aria-hidden="true"
          className="absolute top-0.5 h-6 w-0.5 rounded-full bg-foreground"
          style={{ left: `${cost}%` }}
        />
        <span
          aria-hidden="true"
          className={cn('absolute top-0.5 h-6 w-0.5 rounded-full', gain ? 'bg-banked' : 'bg-destructive')}
          style={{ left: `${price}%` }}
        />
      </div>
      <div className="mt-1 flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
        {c.costA != null ? (
          <span>
            纯股票成本 <span className="num text-foreground/80">{money(c.costA)}</span>
          </span>
        ) : <span />}
        <span>{gain ? '现价高于成本线' : '现价低于成本线'}</span>
      </div>
    </div>
  );
}

function CampaignCard({ campaign: c, quote, note, onOpen, variant = 'row' }: { campaign: Campaign; quote?: Price; note?: string; onOpen?: () => void; variant?: 'row' | 'panel' }) {
  return (
    <article className={`campaign-card rounded-lg border bg-card p-4 shadow-xs/5 transition-colors${variant === 'panel' ? ' panel-card' : ''}`}>
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div>
          <div className="symbol-title flex flex-wrap items-center gap-2">
            <h2 className="font-heading text-lg font-semibold">{c.symbol}</h2>
            <Badge variant="secondary" size="sm">
              {c.status === 'active' ? '进行中' : '已结束'}
            </Badge>
            {c.status === 'active' && c.safetyMargin != null && c.safetyMargin < 0 && (
              <Badge variant="warning" size="sm">
                <TriangleAlert className="size-3" />
                已跌破成本
              </Badge>
            )}
          </div>
          <p className="campaign-meta mt-1 text-xs text-muted-foreground">
            {c.shares ? `持有 ${c.shares} 股` : c.status === 'closed' ? '战役已结算' : '建仓前收租'}
          </p>
        </div>
        <div className="campaign-price text-right">
          <span className="text-xs text-muted-foreground">标的参考价</span>
          <strong className="num block text-lg font-medium">{money(c.price)}</strong>
          <small className="block text-xs text-muted-foreground">
            {c.safetyMargin != null ? `距成本线 ${percent(c.safetyMargin)}` : '在行情页更新'}
          </small>
          <small className="block text-xs text-muted-foreground">{quoteTime(quote)}{quote?.quotedAt ? ' · 可能延迟' : ''}</small>
        </div>
      </div>

      <WheelCycle campaign={c} />

      <div className="campaign-cost mt-4">
        <div className="cost-focus">
          <span className="cost-label text-xs text-muted-foreground">
            {c.status === 'closed'
              ? <GlossaryTerm id="realizedPnl" />
              : c.shares
                ? <GlossaryTerm id="costB">已落袋有效成本 / 股</GlossaryTerm>
                : <GlossaryTerm id="premiumRealized">累计已落袋净收租</GlossaryTerm>}
          </span>
          <strong className="num mt-0.5 block text-[2rem] leading-none font-semibold tracking-tight">
            {c.status === 'closed' ? pnlLabel(c.realizedPnl) : money(c.shares ? c.costB : c.premiumRealized)}
          </strong>
          {c.costB != null && c.costB <= 0 && <small className="text-xs text-success-foreground">成本已归零</small>}
        </div>
        {c.status !== 'closed' && <CostRuler campaign={c} />}
        {variant === 'row' && (
          <div className="cost-breakdown mt-4 grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-4">
            <div className="grid gap-0.5"><span className="text-xs text-muted-foreground"><GlossaryTerm id="costA" /></span><strong className="num text-sm font-medium">{money(c.costA)}</strong></div>
            <div className="grid gap-0.5"><span className="text-xs text-muted-foreground"><GlossaryTerm id="costC" /></span><strong className="num text-sm font-medium">{money(c.costC)}</strong></div>
            <div className="grid gap-0.5"><span className="text-xs text-muted-foreground"><GlossaryTerm id="premiumRealized" /></span><strong className="num text-sm font-medium text-banked">{money(c.premiumRealized)}</strong></div>
            <div className="grid gap-0.5"><span className="text-xs text-muted-foreground"><GlossaryTerm id="premiumOpen" /></span><strong className="num text-sm font-medium">{money(c.premiumOpen)}</strong></div>
          </div>
        )}
      </div>

      {note && (
        <p className="campaign-note mt-3 flex items-start gap-1.5 text-xs text-muted-foreground">
          <StickyNote className="mt-0.5 size-3.5 shrink-0" />
          <span className="line-clamp-2">{note}</span>
        </p>
      )}
      <div className="card-bottom mt-4 flex flex-wrap items-center justify-between gap-2 border-t pt-3">
        <span className="text-xs text-muted-foreground">
          {c.nextOption ? `${c.nextOption.openQty} 手 ${c.nextOption.strike}${c.nextOption.right} · ${c.nextOption.expiry} 到期` : `${c.startedAt} 开始 · ${c.cycles} 次了结`}
        </span>
        {onOpen && <Button variant="ghost" size="xs" onClick={onOpen}>查看战役<ChevronRight /></Button>}
      </div>
    </article>
  );
}
