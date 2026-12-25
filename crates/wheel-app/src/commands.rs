//! IPC commands. Each command replays the event log and returns read models;
//! writes append events only, never derived rows.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tauri::State;
use time::macros::format_description;
use time::OffsetDateTime;
use wheel_core::{DerivedState, Event, EventKind, OptionPosition, Right};

use crate::events::{append_requests, append_requests_replacing, build_event, NewEventReq};
use crate::views::{event_view, EventView};
use crate::{
    backup, insights, notifications, option_chain, options_market, restore, store, views, webdav,
    AppState,
};

fn account_or_default(account_id: Option<String>) -> String {
    crate::events::account_or_default(account_id)
}

fn data_dir(state: &AppState) -> PathBuf {
    PathBuf::from(&state.data_dir)
}

fn backups_dir(state: &AppState) -> PathBuf {
    data_dir(state).join(backup::BACKUP_DIR)
}

/// While a restore is staged, every write is refused until the app restarts
/// and swaps the database; otherwise the restored snapshot would lose new rows.
fn ensure_no_pending_restore(state: &AppState) -> Result<(), String> {
    let pending = restore::is_pending(&data_dir(state)).map_err(|error| error.to_string())?;
    if pending {
        Err("已安排恢复，请完全退出并重启应用后再修改账本。".to_string())
    } else {
        Ok(())
    }
}

fn derive(conn: &rusqlite::Connection, account_id: &str) -> Result<DerivedState, String> {
    let events = store::list_events(conn, account_id).map_err(|error| error.to_string())?;
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    store::replay_checked(account_id, &events, settings).map_err(|error| format!("{error:#}"))
}

/// Per-command chain cache. Never shared across commands: a refresh, manual
/// import or restore can replace the quotes underneath it.
struct QuoteBook<'a> {
    conn: &'a rusqlite::Connection,
    now: OffsetDateTime,
    chains: HashMap<String, option_chain::SymbolChain>,
}

struct QuoteInfo {
    valuation: views::OptionValuation,
    chain_status: String,
    chain_fetched_at: Option<String>,
}

impl<'a> QuoteBook<'a> {
    fn new(conn: &'a rusqlite::Connection, now: OffsetDateTime) -> Self {
        Self {
            conn,
            now,
            chains: HashMap::new(),
        }
    }

    fn info(&mut self, position: &OptionPosition, today: time::Date) -> QuoteInfo {
        let symbol = position.contract.underlying.clone();
        if !self.chains.contains_key(&symbol) {
            // A broken chain row must not take the whole holdings page down;
            // treat it as simply unpriced.
            let chain = option_chain::load_symbol(self.conn, &symbol).unwrap_or_else(|_| {
                option_chain::SymbolChain {
                    snapshot: None,
                    quotes: HashMap::new(),
                }
            });
            self.chains.insert(symbol.clone(), chain);
        }
        let now = self.now;
        let chain = self.chains.get(&symbol).expect("inserted above");
        let quote = chain.quote(&position.contract);
        let (mut chain_status, chain_fetched_at) = match &chain.snapshot {
            Some(snapshot) => (
                views::chain_freshness(&snapshot.fetched_at, now),
                Some(snapshot.fetched_at.clone()),
            ),
            None => ("missing".to_string(), None),
        };
        // A held expiry beyond the stored chain — or beyond what the provider
        // will return at all — is not a stale snapshot, it simply has no quote
        // in range. Label it so the table does not imply the price is current.
        if quote.is_none() && chain.snapshot.is_some() && position.contract.expiry >= today {
            let covered_through = chain.quotes.keys().map(|key| key.expiry).max();
            let beyond_chain = covered_through.is_some_and(|last| position.contract.expiry > last);
            if beyond_chain
                || !options_market::expiry_within_window(position.contract.expiry, today)
            {
                chain_status = "out_of_range".to_string();
            }
        }
        QuoteInfo {
            valuation: views::option_valuation(position, quote, today),
            chain_status,
            chain_fetched_at,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub include_dividends_in_cost: bool,
    pub reminder_lead_days: i64,
    pub auto_backup_enabled: bool,
    pub auto_backup_keep: u32,
    pub system_notifications_enabled: bool,
    pub close_to_tray: bool,
    pub alert_rules: insights::AlertRules,
}

fn settings_view(
    conn: &rusqlite::Connection,
    settings: wheel_core::Settings,
) -> Result<SettingsView, String> {
    let preferences = store::get_preferences(conn).map_err(|error| error.to_string())?;
    Ok(SettingsView {
        include_dividends_in_cost: settings.include_dividends_in_cost,
        reminder_lead_days: preferences.reminder_lead_days,
        auto_backup_enabled: preferences.auto_backup_enabled,
        auto_backup_keep: preferences.auto_backup_keep,
        system_notifications_enabled: preferences.system_notifications_enabled,
        close_to_tray: preferences.close_to_tray,
        alert_rules: insights::load_rules(conn).map_err(|error| error.to_string())?,
    })
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let conn = state.conn();
    let settings = store::get_settings(&conn).map_err(|error| error.to_string())?;
    settings_view(&conn, settings)
}

#[tauri::command]
pub fn set_settings(
    state: State<'_, AppState>,
    include_dividends_in_cost: bool,
) -> Result<SettingsView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    let settings =
        store::set_settings(&conn, include_dividends_in_cost).map_err(|error| error.to_string())?;
    settings_view(&conn, settings)
}

#[tauri::command]
pub fn set_preferences(
    state: State<'_, AppState>,
    reminder_lead_days: i64,
    auto_backup_enabled: bool,
    auto_backup_keep: u32,
    system_notifications_enabled: bool,
    close_to_tray: bool,
) -> Result<SettingsView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    let preferences = store::Preferences {
        reminder_lead_days,
        auto_backup_enabled,
        auto_backup_keep,
        system_notifications_enabled,
        close_to_tray,
    };
    store::set_preferences(&conn, preferences).map_err(|error| error.to_string())?;
    let settings = store::get_settings(&conn).map_err(|error| error.to_string())?;
    settings_view(&conn, settings)
}

const VISION_BASE_URL_KEY: &str = "vision.baseUrl";
const VISION_MODEL_KEY: &str = "vision.model";
const VISION_API_KEY_KEY: &str = "vision.apiKey";
const VISION_ENABLED_KEY: &str = "vision.enabled";
const VISION_CONSENT_KEY: &str = "vision.consent";
const DEFAULT_VISION_BASE_URL: &str = "https://api.openai.com/v1";
const DEFAULT_VISION_MODEL: &str = "gpt-4o";

/// Settings exposed to the UI. The API key itself never crosses IPC; only a
/// boolean and the last four characters are returned.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VisionSettingsView {
    pub base_url: String,
    pub model: String,
    pub has_key: bool,
    pub key_hint: String,
    pub enabled: bool,
    pub consent: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionSettingsReq {
    pub base_url: String,
    pub model: String,
    /// `None` keeps the saved key; `Some("")` clears it.
    #[serde(default)]
    pub api_key: Option<String>,
    pub enabled: bool,
    pub consent: bool,
}

struct VisionSettingsState {
    view: VisionSettingsView,
    key: String,
}

fn setting_bool(conn: &rusqlite::Connection, key: &str, default: bool) -> Result<bool, String> {
    match store::get_setting_value(conn, key).map_err(|error| error.to_string())? {
        Some(value) => match value.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("设置 {key} 的值无效")),
        },
        None => Ok(default),
    }
}

fn vision_settings_state(conn: &rusqlite::Connection) -> Result<VisionSettingsState, String> {
    let base_url = store::get_setting_value(conn, VISION_BASE_URL_KEY)
        .map_err(|error| error.to_string())?
        .unwrap_or_else(|| DEFAULT_VISION_BASE_URL.to_string());
    let model = store::get_setting_value(conn, VISION_MODEL_KEY)
        .map_err(|error| error.to_string())?
        .unwrap_or_else(|| DEFAULT_VISION_MODEL.to_string());
    let key = store::get_setting_value(conn, VISION_API_KEY_KEY)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let hint = key
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    Ok(VisionSettingsState {
        view: VisionSettingsView {
            base_url,
            model,
            has_key: !key.trim().is_empty(),
            key_hint: hint,
            enabled: setting_bool(conn, VISION_ENABLED_KEY, false)?,
            consent: setting_bool(conn, VISION_CONSENT_KEY, false)?,
        },
        key,
    })
}

fn vision_config(conn: &rusqlite::Connection) -> Result<crate::vision::VisionConfig, String> {
    let state = vision_settings_state(conn)?;
    if !state.view.enabled {
        return Err("AI 截图识别未启用，请前往设置 → AI 识别。".to_string());
    }
    if !state.view.consent {
        return Err("请先在设置 → AI 识别中同意隐私说明。".to_string());
    }
    if state.key.trim().is_empty() {
        return Err("请先在设置 → AI 识别中保存 API Key。".to_string());
    }
    Ok(crate::vision::VisionConfig {
        base_url: state.view.base_url,
        model: state.view.model,
        api_key: state.key,
    })
}

#[tauri::command]
pub fn get_vision_settings(state: State<'_, AppState>) -> Result<VisionSettingsView, String> {
    let conn = state.conn();
    Ok(vision_settings_state(&conn)?.view)
}

fn set_vision_for(
    conn: &rusqlite::Connection,
    req: VisionSettingsReq,
) -> Result<VisionSettingsView, String> {
    let base_url = crate::vision::normalize_base_url(&req.base_url)?;
    if base_url.len() > 300 {
        return Err("Base URL 过长。".to_string());
    }
    let model = crate::vision::validate_model(&req.model)?;
    if model.len() > 100 {
        return Err("模型名称过长。".to_string());
    }
    let existing = vision_settings_state(conn)?.key;
    let replace_key = req.api_key.is_some();
    let key = match req.api_key {
        Some(raw) if raw.trim().is_empty() => String::new(),
        Some(raw) => crate::vision::validate_api_key(&raw)?,
        None => existing,
    };
    if req.enabled && key.trim().is_empty() {
        return Err("启用 AI 截图识别前请先保存 API Key。".to_string());
    }
    if req.enabled && !req.consent {
        return Err("启用前请先阅读并同意隐私说明。".to_string());
    }

    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    store::set_setting_value(&tx, VISION_BASE_URL_KEY, &base_url)
        .map_err(|error| error.to_string())?;
    store::set_setting_value(&tx, VISION_MODEL_KEY, &model).map_err(|error| error.to_string())?;
    store::set_setting_value(
        &tx,
        VISION_ENABLED_KEY,
        if req.enabled { "true" } else { "false" },
    )
    .map_err(|error| error.to_string())?;
    store::set_setting_value(
        &tx,
        VISION_CONSENT_KEY,
        if req.consent { "true" } else { "false" },
    )
    .map_err(|error| error.to_string())?;
    if replace_key {
        store::set_setting_value(&tx, VISION_API_KEY_KEY, &key)
            .map_err(|error| error.to_string())?;
    }
    tx.commit().map_err(|error| error.to_string())?;
    Ok(vision_settings_state(conn)?.view)
}

#[tauri::command]
pub fn set_vision_settings(
    state: State<'_, AppState>,
    req: VisionSettingsReq,
) -> Result<VisionSettingsView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    set_vision_for(&conn, req)
}

#[tauri::command]
pub fn dashboard(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<views::DashboardView, String> {
    let account_id = account_or_default(account_id);
    dashboard_for(&state.conn(), &account_id)
}

fn summary_view(derived: &DerivedState) -> views::SummaryView {
    views::summary(derived)
}

fn dashboard_for(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> Result<views::DashboardView, String> {
    let derived = derive(conn, account_id)?;
    let prices = store::latest_prices(conn).map_err(|error| error.to_string())?;
    let today = store::today();

    let mut campaigns: Vec<views::CampaignCardView> = derived
        .campaigns
        .iter()
        .map(|campaign| {
            views::campaign_card(
                campaign,
                &derived,
                prices.get(&campaign.symbol).copied(),
                today,
            )
        })
        .collect();
    campaigns.sort_by(|a, b| {
        let rank = |status: &str| if status == "active" { 0 } else { 1 };
        rank(&a.status)
            .cmp(&rank(&b.status))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });

    let summary = summary_view(&derived);

    Ok(views::DashboardView {
        account_id: account_id.to_string(),
        as_of: today.to_string(),
        summary,
        campaigns,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountOverviewView {
    pub id: String,
    pub name: String,
    pub premium_realized: f64,
    pub premium_open: f64,
    pub active_campaigns: usize,
    pub open_positions: usize,
    pub open_contracts: u32,
    pub collateral: f64,
    pub shares_held: u32,
    pub account_cash: f64,
    pub cash_deposits: f64,
    pub cash_withdrawals: f64,
    pub cash_tracked: bool,
    pub cash_coverage: Option<f64>,
    pub cash_shortfall: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewTotalsView {
    pub account_count: usize,
    pub cash_tracked_accounts: usize,
    pub untracked_accounts: usize,
    pub untracked_put_accounts: usize,
    pub premium_realized: f64,
    pub premium_open: f64,
    pub active_campaigns: usize,
    pub open_positions: usize,
    pub open_contracts: u32,
    pub collateral: f64,
    pub tracked_collateral: f64,
    pub shares_held: u32,
    /// Cash is summed only over accounts that recorded a deposit or withdrawal,
    /// because other accounts' cash flow is not a balance.
    pub account_cash: f64,
    pub cash_deposits: f64,
    pub cash_withdrawals: f64,
    pub cash_coverage: Option<f64>,
    /// Sum of each tracked account's own deficit; a surplus elsewhere does not
    /// offset a deficit that would still need funding.
    pub cash_shortfall: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllAccountsView {
    pub as_of: String,
    pub accounts: Vec<AccountOverviewView>,
    pub totals: OverviewTotalsView,
}

#[tauri::command]
pub fn all_accounts_overview(state: State<'_, AppState>) -> Result<AllAccountsView, String> {
    overview_for(&state.conn())
}

fn overview_for(conn: &rusqlite::Connection) -> Result<AllAccountsView, String> {
    let mut accounts = Vec::new();
    for account in store::list_accounts(conn).map_err(|error| format!("{error:#}"))? {
        if account.archived_at.is_some() {
            continue;
        }
        let summary = summary_view(&derive(conn, &account.id)?);
        accounts.push(AccountOverviewView {
            id: account.id,
            name: account.name,
            premium_realized: summary.premium_realized,
            premium_open: summary.premium_open,
            active_campaigns: summary.active_campaigns,
            open_positions: summary.open_positions,
            open_contracts: summary.open_contracts,
            collateral: summary.collateral,
            shares_held: summary.shares_held,
            account_cash: summary.account_cash,
            cash_deposits: summary.cash_deposits,
            cash_withdrawals: summary.cash_withdrawals,
            cash_tracked: summary.cash_tracked,
            cash_coverage: summary.cash_coverage,
            cash_shortfall: summary.cash_shortfall,
        });
    }

    let mut totals = OverviewTotalsView {
        account_count: accounts.len(),
        cash_tracked_accounts: 0,
        untracked_accounts: 0,
        untracked_put_accounts: 0,
        premium_realized: 0.0,
        premium_open: 0.0,
        active_campaigns: 0,
        open_positions: 0,
        open_contracts: 0,
        collateral: 0.0,
        tracked_collateral: 0.0,
        shares_held: 0,
        account_cash: 0.0,
        cash_deposits: 0.0,
        cash_withdrawals: 0.0,
        cash_coverage: None,
        cash_shortfall: 0.0,
    };
    for account in &accounts {
        totals.premium_realized += account.premium_realized;
        totals.premium_open += account.premium_open;
        totals.active_campaigns += account.active_campaigns;
        totals.open_positions += account.open_positions;
        totals.open_contracts += account.open_contracts;
        totals.collateral += account.collateral;
        totals.shares_held += account.shares_held;
        if account.cash_tracked {
            totals.cash_tracked_accounts += 1;
            totals.account_cash += account.account_cash;
            totals.cash_deposits += account.cash_deposits;
            totals.cash_withdrawals += account.cash_withdrawals;
            totals.tracked_collateral += account.collateral;
            totals.cash_shortfall += account.cash_shortfall;
        } else {
            totals.untracked_accounts += 1;
            if account.collateral > 0.0 {
                totals.untracked_put_accounts += 1;
            }
        }
    }
    totals.cash_coverage = (totals.tracked_collateral > 0.0)
        .then_some(totals.account_cash / totals.tracked_collateral);

    Ok(AllAccountsView {
        as_of: store::today().to_string(),
        accounts,
        totals,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HoldingView {
    pub account_id: String,
    pub account_name: String,
    pub campaign_id: String,
    pub symbol: String,
    pub shares: u32,
    /// Track A: pure share cost per share, before any premium.
    pub cost_a: Option<f64>,
    /// Track B: effective cost per share after realized premium (and dividends
    /// when the setting includes them). This is the "actual cost" users act on.
    pub cost_b: Option<f64>,
    /// Track C': effective cost including premium from still-open options.
    pub cost_c: Option<f64>,
    /// Latest saved reference price; `None` when the symbol has no quote yet.
    pub price: Option<f64>,
    pub market_value: Option<f64>,
    /// `cost_b * shares`, the basis the unrealized P&L is measured against.
    pub cost_basis: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub unrealized_pct: Option<f64>,
    pub premium_realized: f64,
    pub premium_open: f64,
    pub dividends: f64,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HoldingOptionView {
    pub account_id: String,
    pub account_name: String,
    pub campaign_id: String,
    pub symbol: String,
    pub contract: String,
    pub right: String,
    pub strike: f64,
    pub expiry: String,
    pub days_left: i64,
    pub open_qty: u32,
    pub multiplier: u32,
    pub avg_credit: f64,
    /// Share obligation for a short put; zero for calls.
    pub collateral: f64,
    pub mark: Option<f64>,
    pub chain_status: String,
    pub chain_fetched_at: Option<String>,
    pub close_cost: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub unrealized_pct: Option<f64>,
    pub collateral_return_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HoldingsTotalsView {
    pub account_count: usize,
    pub holding_count: usize,
    pub priced_holdings: usize,
    pub unpriced_holdings: usize,
    pub total_shares: u32,
    /// Money totals cover only holdings that have a reference price, so the
    /// cost basis and P&L denominator always describe the same shares.
    pub market_value: f64,
    pub cost_basis: f64,
    pub unrealized_pnl: f64,
    pub unrealized_pct: Option<f64>,
    pub premium_realized: f64,
    pub premium_open: f64,
    pub option_count: usize,
    pub open_contracts: u32,
    pub option_collateral: f64,
    pub option_priced_count: usize,
    pub option_unpriced_count: usize,
    pub option_close_cost: f64,
    pub option_unrealized_pnl: f64,
    pub option_unrealized_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllHoldingsView {
    pub as_of: String,
    pub holdings: Vec<HoldingView>,
    pub options: Vec<HoldingOptionView>,
    pub totals: HoldingsTotalsView,
}

#[tauri::command]
pub fn all_holdings_overview(state: State<'_, AppState>) -> Result<AllHoldingsView, String> {
    holdings_for(&state.conn())
}

fn holdings_for(conn: &rusqlite::Connection) -> Result<AllHoldingsView, String> {
    let prices = store::latest_prices(conn).map_err(|error| error.to_string())?;
    let today = store::today();
    let mut book = QuoteBook::new(conn, OffsetDateTime::now_utc());
    let mut holdings = Vec::new();
    let mut options = Vec::new();
    let mut accounts_with_holdings = BTreeSet::new();
    let mut premium_realized = 0.0;
    let mut premium_open = 0.0;

    for account in store::list_accounts(conn).map_err(|error| format!("{error:#}"))? {
        if account.archived_at.is_some() {
            continue;
        }
        let derived = derive(conn, &account.id)?;
        premium_realized += derived.total_premium_realized();
        premium_open += derived.total_premium_open();

        for campaign in derived
            .campaigns
            .iter()
            .filter(|campaign| campaign.is_active() && campaign.shares > 0)
        {
            let price = prices.get(&campaign.symbol).copied();
            let cost_a = campaign.cost_a();
            let cost_b = campaign.cost_b(derived.settings.include_dividends_in_cost);
            let cost_c = campaign.cost_c(derived.settings.include_dividends_in_cost);
            let market_value = price.map(|price| price * f64::from(campaign.shares));
            let cost_basis = cost_b.map(|cost| cost * f64::from(campaign.shares));
            let unrealized_pnl = market_value
                .zip(cost_basis)
                .map(|(market, basis)| market - basis);
            let unrealized_pct = cost_basis
                .filter(|basis| *basis > 0.0)
                .zip(unrealized_pnl)
                .map(|(basis, pnl)| pnl / basis);
            accounts_with_holdings.insert(account.id.clone());
            holdings.push(HoldingView {
                account_id: account.id.clone(),
                account_name: account.name.clone(),
                campaign_id: campaign.id.clone(),
                symbol: campaign.symbol.clone(),
                shares: campaign.shares,
                cost_a,
                cost_b,
                cost_c,
                price,
                market_value,
                cost_basis,
                unrealized_pnl,
                unrealized_pct,
                premium_realized: campaign.premium_realized,
                premium_open: campaign.premium_open,
                dividends: campaign.dividends,
                started_at: campaign.started_at.to_string(),
            });
        }

        for position in &derived.positions {
            let collateral = if position.contract.right == Right::Put {
                position.contract.strike
                    * f64::from(position.contract.multiplier)
                    * f64::from(position.open_qty)
            } else {
                0.0
            };
            let info = book.info(position, today);
            accounts_with_holdings.insert(account.id.clone());
            options.push(HoldingOptionView {
                account_id: account.id.clone(),
                account_name: account.name.clone(),
                campaign_id: position.campaign_id.clone(),
                symbol: position.contract.underlying.clone(),
                contract: position.contract.display(),
                right: position.contract.right.as_str().to_string(),
                strike: position.contract.strike,
                expiry: position.contract.expiry.to_string(),
                days_left: (position.contract.expiry - today).whole_days(),
                open_qty: position.open_qty,
                multiplier: position.contract.multiplier,
                avg_credit: position.avg_credit_per_share,
                collateral,
                mark: info.valuation.mark,
                chain_status: info.chain_status,
                chain_fetched_at: info.chain_fetched_at,
                close_cost: info.valuation.close_cost,
                unrealized_pnl: info.valuation.unrealized_pnl,
                unrealized_pct: info.valuation.unrealized_pct,
                collateral_return_pct: info.valuation.collateral_return_pct,
            });
        }
    }

    holdings.sort_by(|left, right| {
        left.account_name
            .cmp(&right.account_name)
            .then_with(|| left.symbol.cmp(&right.symbol))
    });
    options.sort_by(|left, right| {
        left.expiry
            .cmp(&right.expiry)
            .then_with(|| left.account_name.cmp(&right.account_name))
            .then_with(|| left.contract.cmp(&right.contract))
    });

    let priced: Vec<&HoldingView> = holdings
        .iter()
        .filter(|holding| holding.unrealized_pnl.is_some())
        .collect();
    let market_value: f64 = priced
        .iter()
        .filter_map(|holding| holding.market_value)
        .sum();
    let cost_basis: f64 = priced.iter().filter_map(|holding| holding.cost_basis).sum();
    let unrealized_pnl = market_value - cost_basis;
    let priced_options: Vec<&HoldingOptionView> = options
        .iter()
        .filter(|option| option.unrealized_pnl.is_some())
        .collect();
    let option_unrealized_pnl: f64 = priced_options
        .iter()
        .filter_map(|option| option.unrealized_pnl)
        .sum();
    let option_credit: f64 = priced_options
        .iter()
        .map(|option| option.avg_credit * f64::from(option.multiplier) * f64::from(option.open_qty))
        .sum();
    let totals = HoldingsTotalsView {
        account_count: accounts_with_holdings.len(),
        holding_count: holdings.len(),
        priced_holdings: priced.len(),
        unpriced_holdings: holdings.len() - priced.len(),
        total_shares: holdings.iter().map(|holding| holding.shares).sum(),
        market_value,
        cost_basis,
        unrealized_pnl,
        unrealized_pct: (cost_basis > 0.0).then_some(unrealized_pnl / cost_basis),
        premium_realized,
        premium_open,
        option_count: options.len(),
        open_contracts: options.iter().map(|option| option.open_qty).sum(),
        option_collateral: options.iter().map(|option| option.collateral).sum(),
        option_priced_count: priced_options.len(),
        option_unpriced_count: options.len() - priced_options.len(),
        option_close_cost: priced_options
            .iter()
            .filter_map(|option| option.close_cost)
            .sum(),
        option_unrealized_pnl,
        option_unrealized_pct: (option_credit > 0.0)
            .then_some(option_unrealized_pnl / option_credit),
    };

    Ok(AllHoldingsView {
        as_of: today.to_string(),
        holdings,
        options,
        totals,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CashMovementView {
    pub date: String,
    pub kind: String,
    pub symbol: String,
    pub note: String,
    pub amount: f64,
    pub balance_after: f64,
}

/// Recent cash movements with a running balance, newest first. Used by the
/// broker reconciliation panel to locate a difference; read-only.
#[tauri::command]
pub fn cash_movements(
    state: State<'_, AppState>,
    account_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<CashMovementView>, String> {
    cash_movements_for(
        &state.conn(),
        &account_or_default(account_id),
        limit.unwrap_or(50),
    )
}

fn cash_movements_for(
    conn: &rusqlite::Connection,
    account_id: &str,
    limit: u32,
) -> Result<Vec<CashMovementView>, String> {
    let events = store::list_events(conn, account_id).map_err(|error| error.to_string())?;
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    let derived = store::replay_checked(account_id, &events, settings)
        .map_err(|error| format!("{error:#}"))?;
    let limit = limit.clamp(1, 500) as usize;
    let mut balance = 0.0;
    let mut items = Vec::new();
    for event in &events {
        let amount = derived.event_cash.get(&event.id).copied().unwrap_or(0.0);
        if amount.abs() < 1e-9 {
            continue;
        }
        balance += amount;
        items.push(CashMovementView {
            date: event.occurred_at.to_string(),
            kind: store::kind_to_str(event.kind).to_string(),
            symbol: event.symbol.clone(),
            note: event.note.clone(),
            amount,
            balance_after: balance,
        });
    }
    if items.len() > limit {
        items.drain(..items.len() - limit);
    }
    items.reverse();
    Ok(items)
}

#[tauri::command]
pub fn campaign_detail(
    state: State<'_, AppState>,
    campaign_id: String,
    account_id: Option<String>,
) -> Result<views::CampaignDetailView, String> {
    let account_id = account_or_default(account_id);
    campaign_detail_for(&state.conn(), &account_id, &campaign_id)
}

fn campaign_detail_for(
    conn: &rusqlite::Connection,
    account_id: &str,
    campaign_id: &str,
) -> Result<views::CampaignDetailView, String> {
    let events = store::list_events(conn, account_id).map_err(|error| error.to_string())?;
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    let derived = store::replay_checked(account_id, &events, settings)
        .map_err(|error| format!("{error:#}"))?;
    let today = store::today();
    let prices = store::latest_prices(conn).map_err(|error| error.to_string())?;
    let campaign = derived
        .campaign(campaign_id)
        .ok_or_else(|| format!("campaign `{campaign_id}` not found"))?;
    let price = prices.get(&campaign.symbol).copied();
    let mut book = QuoteBook::new(conn, OffsetDateTime::now_utc());
    let mut positions = Vec::new();
    for position in derived.positions_for(campaign_id) {
        let mut view = views::position(position, today);
        let info = book.info(position, today);
        views::apply_valuation(
            &mut view,
            &info.valuation,
            info.chain_status,
            info.chain_fetched_at,
        );
        positions.push(view);
    }

    Ok(views::CampaignDetailView {
        campaign: views::campaign_card(campaign, &derived, price, today),
        entries: derived
            .entries_for(campaign_id)
            .into_iter()
            .map(views::entry)
            .collect(),
        positions,
        lots: derived
            .lots
            .iter()
            .filter(|lot| lot.campaign_id == campaign_id)
            .map(views::lot)
            .collect(),
        events: events
            .iter()
            .filter(|event| {
                derived
                    .event_campaigns
                    .get(&event.id)
                    .is_some_and(|id| id == campaign_id)
            })
            .map(|event| {
                let cash = derived.event_cash.get(&event.id).copied().unwrap_or(0.0);
                views::event_view_with_cash(event.clone(), cash)
            })
            .collect(),
        call_scenarios: call_scenarios(&events, &derived, campaign_id)?,
    })
}

fn call_scenarios(
    events: &[Event],
    derived: &DerivedState,
    campaign_id: &str,
) -> Result<Vec<views::CallScenario>, String> {
    let mut scenarios = Vec::new();
    for position in derived
        .positions_for(campaign_id)
        .into_iter()
        .filter(|position| position.contract.right == Right::Call)
    {
        let seq = events
            .iter()
            .map(|event| event.seq)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("projection event sequence overflow")?;
        let mut id = format!("projection-{}", position.contract.id());
        while events.iter().any(|event| event.id == id) {
            id.push('-');
        }
        let at = events
            .iter()
            .map(|event| event.occurred_at)
            .max()
            .unwrap_or(position.contract.expiry)
            .max(position.contract.expiry);
        let assignment = Event::assign_option(
            &derived.account_id,
            &id,
            seq,
            at,
            position.contract.clone(),
            position.open_qty,
            0.0,
        );
        let mut hypothetical = events.to_vec();
        hypothetical.push(assignment);
        let simulated = store::replay_checked(&derived.account_id, &hypothetical, derived.settings)
            .map_err(|error| format!("assignment projection failed: {error:#}"))?;
        let campaign = simulated
            .campaign(campaign_id)
            .ok_or("projected campaign missing")?;
        let shares_sold = position
            .open_qty
            .checked_mul(position.contract.multiplier)
            .ok_or("projection share quantity overflow")?;
        let remaining_contracts = simulated
            .positions_for(campaign_id)
            .iter()
            .try_fold(0u32, |total, p| total.checked_add(p.open_qty))
            .ok_or("projection contract quantity overflow")?;
        let realized_total = campaign.share_pnl
            + campaign.premium_realized
            + campaign.dividends
            + campaign.adjustments;
        let sale_proceeds = position.contract.strike * f64::from(shares_sold);
        if !realized_total.is_finite() || !sale_proceeds.is_finite() {
            return Err("assignment projection produced non-finite totals".to_string());
        }
        scenarios.push(views::CallScenario {
            contract: position.contract.display(),
            qty: position.open_qty,
            shares_sold,
            strike: position.contract.strike,
            assignment_fees: 0.0,
            sale_proceeds,
            share_pnl: campaign.share_pnl,
            premium_realized: campaign.premium_realized,
            dividends: campaign.dividends,
            adjustments: campaign.adjustments,
            realized_total,
            remaining_shares: campaign.shares,
            remaining_contracts,
            closes_campaign: !campaign.is_active(),
        });
    }
    Ok(scenarios)
}

#[tauri::command]
pub fn ledger(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<views::LedgerView, String> {
    let account_id = account_or_default(account_id);
    let conn = state.conn();
    let derived = derive(&conn, &account_id)?;

    let mut entries: Vec<views::EntryView> =
        derived.premium_entries.iter().map(views::entry).collect();
    entries.sort_by(|a, b| {
        b.opened_at
            .cmp(&a.opened_at)
            .then_with(|| a.contract.cmp(&b.contract))
    });

    let total_net = entries.iter().map(|entry| entry.net_premium).sum();
    let total_collateral = entries.iter().map(|entry| entry.collateral).sum();

    Ok(views::LedgerView {
        count: entries.len(),
        entries,
        total_net,
        total_collateral,
    })
}

#[tauri::command]
pub fn monthly_income(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<views::MonthlyIncomeView, String> {
    monthly_income_for(&state.conn(), &account_or_default(account_id))
}

#[derive(Default)]
struct MonthBucket {
    premium: f64,
    dividends: f64,
    fees: f64,
    adjustments: f64,
    closed_entries: u32,
}

fn month_key(date: time::Date) -> String {
    format!("{}-{:02}", date.year(), date.month() as u8)
}

/// Realized income by calendar month. Premium is booked when an option ledger
/// line closes (net of open and close fees); dividends, fees and cash
/// adjustments are booked on their event date. Open premium is excluded.
fn monthly_income_for(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> Result<views::MonthlyIncomeView, String> {
    let events = store::list_events(conn, account_id).map_err(|error| error.to_string())?;
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    let derived = store::replay_checked(account_id, &events, settings)
        .map_err(|error| format!("{error:#}"))?;

    let mut buckets: std::collections::BTreeMap<String, MonthBucket> =
        std::collections::BTreeMap::new();
    for entry in &derived.premium_entries {
        let Some(closed_at) = entry.closed_at else {
            continue;
        };
        let bucket = buckets.entry(month_key(closed_at)).or_default();
        bucket.premium += entry.net_premium;
        bucket.closed_entries += 1;
    }
    for event in &events {
        match event.kind {
            EventKind::Dividend => {
                let amount = derived
                    .event_dividends
                    .get(&event.id)
                    .copied()
                    .unwrap_or(event.price * event.qty as f64);
                buckets
                    .entry(month_key(event.occurred_at))
                    .or_default()
                    .dividends += amount;
            }
            EventKind::Fee => {
                buckets
                    .entry(month_key(event.occurred_at))
                    .or_default()
                    .fees += event.amount;
            }
            EventKind::Adjustment | EventKind::Interest => {
                buckets
                    .entry(month_key(event.occurred_at))
                    .or_default()
                    .adjustments += event.amount;
            }
            _ => {}
        }
    }

    Ok(monthly_view_from(buckets))
}

fn monthly_view_from(buckets: BTreeMap<String, MonthBucket>) -> views::MonthlyIncomeView {
    let mut cumulative = 0.0;
    let months: Vec<views::MonthIncomeView> = buckets
        .into_iter()
        .map(|(month, bucket)| {
            let total = bucket.premium + bucket.dividends - bucket.fees + bucket.adjustments;
            cumulative += total;
            views::MonthIncomeView {
                month,
                premium: bucket.premium,
                dividends: bucket.dividends,
                fees: bucket.fees,
                adjustments: bucket.adjustments,
                total,
                cumulative,
                closed_entries: bucket.closed_entries,
            }
        })
        .collect();

    let mut total = views::MonthIncomeTotalView {
        premium: 0.0,
        dividends: 0.0,
        fees: 0.0,
        adjustments: 0.0,
        total: 0.0,
        closed_entries: 0,
        month_count: months.len(),
    };
    for month in &months {
        total.premium += month.premium;
        total.dividends += month.dividends;
        total.fees += month.fees;
        total.adjustments += month.adjustments;
        total.total += month.total;
        total.closed_entries += month.closed_entries;
    }

    views::MonthlyIncomeView { months, total }
}

#[tauri::command]
pub fn annual_report(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<views::AnnualReportView, String> {
    annual_report_for(&state.conn(), &account_or_default(account_id))
}

#[derive(Clone, Copy)]
enum AnnualLine {
    Premium,
    SharePnl,
    Dividends,
    Fees,
    Adjustments,
}

#[derive(Default, Clone, Copy)]
struct AnnualBucket {
    premium: f64,
    share_pnl: f64,
    dividends: f64,
    fees: f64,
    adjustments: f64,
    closed_entries: u32,
    share_events: u32,
}

impl AnnualBucket {
    fn total(&self) -> f64 {
        self.premium + self.share_pnl + self.dividends - self.fees + self.adjustments
    }
}

#[derive(Default)]
struct AnnualYearAccumulator {
    months: BTreeMap<u32, AnnualBucket>,
    symbols: BTreeMap<String, AnnualBucket>,
    total: AnnualBucket,
}

fn annual_bucket_add(bucket: &mut AnnualBucket, line: AnnualLine, amount: f64) {
    match line {
        AnnualLine::Premium => {
            bucket.premium += amount;
            bucket.closed_entries += 1;
        }
        AnnualLine::SharePnl => {
            bucket.share_pnl += amount;
            bucket.share_events += 1;
        }
        AnnualLine::Dividends => bucket.dividends += amount,
        AnnualLine::Fees => bucket.fees += amount,
        AnnualLine::Adjustments => bucket.adjustments += amount,
    }
}

fn annual_add(
    year: &mut AnnualYearAccumulator,
    month: u32,
    symbol: &str,
    line: AnnualLine,
    amount: f64,
) {
    annual_bucket_add(year.months.entry(month).or_default(), line, amount);
    annual_bucket_add(
        year.symbols.entry(symbol.to_string()).or_default(),
        line,
        amount,
    );
    annual_bucket_add(&mut year.total, line, amount);
}

fn annual_total(bucket: AnnualBucket) -> views::AnnualTotalView {
    views::AnnualTotalView {
        premium: bucket.premium,
        share_pnl: bucket.share_pnl,
        dividends: bucket.dividends,
        fees: bucket.fees,
        adjustments: bucket.adjustments,
        total: bucket.total(),
        closed_entries: bucket.closed_entries,
        share_events: bucket.share_events,
    }
}

/// Realized annual P&L: option premium is booked on the close date, share-leg
/// P&L on the sale / call assignment / cash-in-lieu date, and dividends, fees
/// and cash adjustments on their event date. Open premium and share
/// mark-to-market are excluded. Months and years without activity are omitted.
fn annual_report_for(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> Result<views::AnnualReportView, String> {
    let events = store::list_events(conn, account_id).map_err(|error| error.to_string())?;
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    let derived = store::replay_checked(account_id, &events, settings)
        .map_err(|error| format!("{error:#}"))?;

    let mut by_year: BTreeMap<i32, AnnualYearAccumulator> = BTreeMap::new();

    for entry in &derived.premium_entries {
        let Some(closed_at) = entry.closed_at else {
            continue;
        };
        let year = by_year.entry(closed_at.year()).or_default();
        annual_add(
            year,
            closed_at.month() as u32,
            &entry.contract.underlying,
            AnnualLine::Premium,
            entry.net_premium,
        );
    }

    for event in &events {
        let share_pnl = derived.event_share_pnl.get(&event.id).copied();
        let dividend = (event.kind == EventKind::Dividend).then(|| {
            derived
                .event_dividends
                .get(&event.id)
                .copied()
                .unwrap_or(event.price * f64::from(event.qty))
        });
        let fee = (event.kind == EventKind::Fee).then_some(event.amount);
        let adjustment = matches!(event.kind, EventKind::Adjustment | EventKind::Interest)
            .then_some(event.amount);
        if share_pnl.is_none() && dividend.is_none() && fee.is_none() && adjustment.is_none() {
            continue;
        }
        let year = by_year.entry(event.occurred_at.year()).or_default();
        let month = event.occurred_at.month() as u32;
        // Account-level fees and interest have no symbol; keep them visible
        // instead of producing an empty attribution row.
        let symbol = if event.symbol.trim().is_empty() {
            "账户级"
        } else {
            event.symbol.as_str()
        };
        if let Some(amount) = share_pnl {
            annual_add(year, month, symbol, AnnualLine::SharePnl, amount);
        }
        if let Some(amount) = dividend {
            annual_add(year, month, symbol, AnnualLine::Dividends, amount);
        }
        if let Some(amount) = fee {
            annual_add(year, month, symbol, AnnualLine::Fees, amount);
        }
        if let Some(amount) = adjustment {
            annual_add(year, month, symbol, AnnualLine::Adjustments, amount);
        }
    }

    Ok(annual_report_from(by_year))
}

fn annual_report_from(by_year: BTreeMap<i32, AnnualYearAccumulator>) -> views::AnnualReportView {
    let mut reports = Vec::with_capacity(by_year.len());
    for (year_number, year) in by_year {
        let mut cumulative = 0.0;
        let months: Vec<views::AnnualMonthView> = year
            .months
            .iter()
            .map(|(&month_number, bucket)| {
                cumulative += bucket.total();
                views::AnnualMonthView {
                    month: format!("{year_number}-{month_number:02}"),
                    premium: bucket.premium,
                    share_pnl: bucket.share_pnl,
                    dividends: bucket.dividends,
                    fees: bucket.fees,
                    adjustments: bucket.adjustments,
                    total: bucket.total(),
                    cumulative,
                    closed_entries: bucket.closed_entries,
                    share_events: bucket.share_events,
                }
            })
            .collect();
        let mut symbols: Vec<views::AnnualSymbolView> = year
            .symbols
            .into_iter()
            .map(|(symbol, bucket)| views::AnnualSymbolView {
                symbol,
                premium: bucket.premium,
                share_pnl: bucket.share_pnl,
                dividends: bucket.dividends,
                fees: bucket.fees,
                adjustments: bucket.adjustments,
                total: bucket.total(),
            })
            .collect();
        symbols.sort_by(|left, right| {
            right
                .total
                .abs()
                .total_cmp(&left.total.abs())
                .then_with(|| left.symbol.cmp(&right.symbol))
        });
        reports.push(views::AnnualYearView {
            year: year_number,
            months,
            symbols,
            total: annual_total(year.total),
        });
    }

    let available_years = reports.iter().map(|report| report.year).collect();
    views::AnnualReportView {
        available_years,
        years: reports,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountReportView {
    pub account_id: String,
    pub account_name: String,
    pub monthly: views::MonthlyIncomeView,
    pub annual: views::AnnualReportView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllAccountsReportsView {
    pub as_of: String,
    pub accounts: Vec<AccountReportView>,
    pub monthly: views::MonthlyIncomeView,
    pub annual: views::AnnualReportView,
}

#[tauri::command]
pub fn all_accounts_reports(state: State<'_, AppState>) -> Result<AllAccountsReportsView, String> {
    all_accounts_reports_for(&state.conn())
}

/// Per-account monthly and annual reports plus a merged view. Each account's
/// history is replayed on its own, so combined premium never crosses accounts.
fn all_accounts_reports_for(conn: &rusqlite::Connection) -> Result<AllAccountsReportsView, String> {
    let mut accounts = Vec::new();
    for account in store::list_accounts(conn).map_err(|error| format!("{error:#}"))? {
        if account.archived_at.is_some() {
            continue;
        }
        accounts.push(AccountReportView {
            monthly: monthly_income_for(conn, &account.id)?,
            annual: annual_report_for(conn, &account.id)?,
            account_id: account.id,
            account_name: account.name,
        });
    }
    accounts.sort_by(|left, right| {
        left.account_name
            .cmp(&right.account_name)
            .then_with(|| left.account_id.cmp(&right.account_id))
    });
    let monthly = merge_monthly(accounts.iter().map(|account| &account.monthly));
    let annual = merge_annual(accounts.iter().map(|account| &account.annual));
    Ok(AllAccountsReportsView {
        as_of: store::today().to_string(),
        accounts,
        monthly,
        annual,
    })
}

fn merge_monthly<'a>(
    reports: impl Iterator<Item = &'a views::MonthlyIncomeView>,
) -> views::MonthlyIncomeView {
    let mut buckets: BTreeMap<String, MonthBucket> = BTreeMap::new();
    for report in reports {
        for month in &report.months {
            let bucket = buckets.entry(month.month.clone()).or_default();
            bucket.premium += month.premium;
            bucket.dividends += month.dividends;
            bucket.fees += month.fees;
            bucket.adjustments += month.adjustments;
            bucket.closed_entries += month.closed_entries;
        }
    }
    monthly_view_from(buckets)
}

fn merge_annual<'a>(
    reports: impl Iterator<Item = &'a views::AnnualReportView>,
) -> views::AnnualReportView {
    let mut by_year: BTreeMap<i32, AnnualYearAccumulator> = BTreeMap::new();
    for report in reports {
        for year in &report.years {
            let accumulator = by_year.entry(year.year).or_default();
            for month in &year.months {
                let Some(month_number) = month
                    .month
                    .rsplit('-')
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                else {
                    continue;
                };
                let bucket = accumulator.months.entry(month_number).or_default();
                bucket.premium += month.premium;
                bucket.share_pnl += month.share_pnl;
                bucket.dividends += month.dividends;
                bucket.fees += month.fees;
                bucket.adjustments += month.adjustments;
                bucket.closed_entries += month.closed_entries;
                bucket.share_events += month.share_events;
            }
            for symbol in &year.symbols {
                let bucket = accumulator
                    .symbols
                    .entry(symbol.symbol.clone())
                    .or_default();
                bucket.premium += symbol.premium;
                bucket.share_pnl += symbol.share_pnl;
                bucket.dividends += symbol.dividends;
                bucket.fees += symbol.fees;
                bucket.adjustments += symbol.adjustments;
            }
            accumulator.total.premium += year.total.premium;
            accumulator.total.share_pnl += year.total.share_pnl;
            accumulator.total.dividends += year.total.dividends;
            accumulator.total.fees += year.total.fees;
            accumulator.total.adjustments += year.total.adjustments;
            accumulator.total.closed_entries += year.total.closed_entries;
            accumulator.total.share_events += year.total.share_events;
        }
    }
    annual_report_from(by_year)
}

#[tauri::command]
pub fn list_events(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<EventView>, String> {
    let conn = state.conn();
    let events = store::list_events(&conn, &account_or_default(account_id))
        .map_err(|error| error.to_string())?;
    Ok(events.into_iter().map(event_view).collect())
}

/// Manual "check now" entry used by the tray and the expiry centre. The hourly
/// worker calls the same scanner in the background.
#[tauri::command]
pub fn check_expiries(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<notifications::CheckSummary, String> {
    let conn = state.conn();
    let summary = notifications::check_and_notify(&conn, |title, body| {
        notifications::send(&app, title, body)
    })
    .map_err(|error| format!("{error:#}"))?;
    notifications::update_tray_tooltip(&app, &summary);
    Ok(summary)
}

#[tauri::command]
pub fn send_test_notification(app: tauri::AppHandle) -> Result<(), String> {
    notifications::send(
        &app,
        "Wheel Tracker · 测试通知",
        "系统通知已可用；到期提醒会在这里出现。",
    )
}

#[tauri::command]
pub fn positions(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<views::PositionView>, String> {
    positions_for(&state.conn(), &account_or_default(account_id))
}

fn positions_for(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> Result<Vec<views::PositionView>, String> {
    let derived = derive(conn, account_id)?;
    let today = store::today();
    let mut book = QuoteBook::new(conn, OffsetDateTime::now_utc());
    let mut views_out = Vec::with_capacity(derived.positions.len());
    for position in &derived.positions {
        let mut view = views::position(position, today);
        let info = book.info(position, today);
        views::apply_valuation(
            &mut view,
            &info.valuation,
            info.chain_status,
            info.chain_fetched_at,
        );
        views_out.push(view);
    }
    Ok(views_out)
}

#[tauri::command]
pub fn add_event(state: State<'_, AppState>, req: NewEventReq) -> Result<String, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    let mut ids = append_requests(&conn, vec![req])?;
    Ok(ids.remove(0))
}

#[tauri::command]
pub fn add_events(
    state: State<'_, AppState>,
    reqs: Vec<NewEventReq>,
) -> Result<Vec<String>, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    append_requests(&conn, reqs)
}

#[tauri::command]
pub fn update_event(
    state: State<'_, AppState>,
    event_id: String,
    req: NewEventReq,
) -> Result<String, String> {
    ensure_no_pending_restore(&state)?;
    update_event_for(&state.conn(), &event_id, req)
}

/// Correct one live event in place. Id, sequence and account are preserved; the
/// complete history is replayed before writing, so dependent later events block
/// the edit instead of silently producing a broken ledger.
fn update_event_for(
    conn: &rusqlite::Connection,
    event_id: &str,
    req: NewEventReq,
) -> Result<String, String> {
    let existing = store::get_event(conn, event_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "要修改的交易不存在或已撤销。".to_string())?;
    let event = build_event(&req, &existing.account_id, &existing.id, existing.seq)?;
    if !store::update_event(conn, &event).map_err(|error| format!("{error:#}"))? {
        return Err("要修改的交易不存在或已撤销。".to_string());
    }
    Ok(existing.id)
}

#[tauri::command]
pub fn delete_event(state: State<'_, AppState>, event_id: String) -> Result<bool, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    store::delete_event(&conn, &event_id).map_err(|error| error.to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogView {
    pub entries: Vec<store::AuditEntry>,
}

/// Read the append-only event audit trail. `account_id` empty means every
/// account; `action` may be insert, update or delete.
#[tauri::command]
pub fn audit_log(
    state: State<'_, AppState>,
    account_id: Option<String>,
    action: Option<String>,
    limit: Option<u32>,
) -> Result<AuditLogView, String> {
    audit_log_for(&state.conn(), account_id, action, limit)
}

fn audit_log_for(
    conn: &rusqlite::Connection,
    account_id: Option<String>,
    action: Option<String>,
    limit: Option<u32>,
) -> Result<AuditLogView, String> {
    let account_id = account_id.filter(|value| !value.trim().is_empty());
    let action = action.filter(|value| !value.trim().is_empty());
    if let Some(value) = action.as_deref() {
        if !matches!(value, "insert" | "update" | "delete") {
            return Err(format!("未知的审计动作 `{value}`"));
        }
    }
    let entries = store::list_audit(
        conn,
        account_id.as_deref(),
        action.as_deref(),
        limit.unwrap_or(200),
    )
    .map_err(|error| format!("{error:#}"))?;
    Ok(AuditLogView { entries })
}

const CAMPAIGN_NOTE_LIMIT: usize = 4000;

#[tauri::command]
pub fn campaign_notes(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<store::CampaignNote>, String> {
    let account_id = account_or_default(account_id);
    campaign_notes_for(&state.conn(), &account_id)
}

fn campaign_notes_for(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> Result<Vec<store::CampaignNote>, String> {
    store::list_campaign_notes(conn, account_id).map_err(|error| format!("{error:#}"))
}

/// Save or clear the investment thesis for one campaign. The campaign must
/// still exist in the replayed ledger so notes cannot attach to stale ids.
#[tauri::command]
pub fn set_campaign_note(
    state: State<'_, AppState>,
    account_id: Option<String>,
    campaign_id: String,
    note: String,
) -> Result<Option<store::CampaignNote>, String> {
    ensure_no_pending_restore(&state)?;
    let account_id = account_or_default(account_id);
    set_campaign_note_for(&state.conn(), &account_id, &campaign_id, &note)
}

fn set_campaign_note_for(
    conn: &rusqlite::Connection,
    account_id: &str,
    campaign_id: &str,
    note: &str,
) -> Result<Option<store::CampaignNote>, String> {
    let note = note.trim();
    if note.chars().count() > CAMPAIGN_NOTE_LIMIT {
        return Err(format!("战役笔记最多 {CAMPAIGN_NOTE_LIMIT} 字"));
    }
    let derived = derive(conn, account_id)?;
    if !derived
        .campaigns
        .iter()
        .any(|campaign| campaign.id == campaign_id)
    {
        return Err("战役不存在或已被账本变更移除，请刷新后重试。".to_string());
    }
    store::set_campaign_note(conn, account_id, campaign_id, note)
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn set_price(
    state: State<'_, AppState>,
    symbol: String,
    date: String,
    close: f64,
) -> Result<(), String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    let date = store::parse_date(&date).map_err(|error| error.to_string())?;
    store::upsert_price(&conn, &symbol.trim().to_ascii_uppercase(), date, close)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn list_prices(state: State<'_, AppState>) -> Result<Vec<views::PriceView>, String> {
    let conn = state.conn();
    let prices = store::list_prices(&conn).map_err(|error| error.to_string())?;
    Ok(prices)
}

#[tauri::command]
pub async fn search_symbols(query: String) -> Result<Vec<views::SymbolMatch>, String> {
    crate::market::search(&query).await
}

#[tauri::command]
pub async fn fetch_quote(symbol: String) -> Result<views::MarketQuote, String> {
    crate::market::fetch(&symbol).await
}

#[tauri::command]
pub async fn refresh_quotes(
    state: State<'_, AppState>,
    symbols: Vec<String>,
) -> Result<views::RefreshQuotesView, String> {
    ensure_no_pending_restore(&state)?;
    if symbols.len() > crate::market::MAX_SYMBOLS {
        return Err("一次最多刷新 50 个标的".into());
    }
    let mut valid = Vec::new();
    let mut failed = Vec::new();
    for symbol in symbols {
        match crate::market::normalize_symbol(&symbol) {
            Ok(symbol) if !valid.contains(&symbol) => valid.push(symbol),
            Ok(_) => {}
            Err(error) => failed.push(views::QuoteFailure { symbol, error }),
        }
    }
    // All network I/O finishes before acquiring the SQLite mutex.
    let (quotes, errors) = match crate::market::fetch_batch(&valid).await {
        Ok(result) => result,
        Err(error) => {
            failed.extend(valid.into_iter().map(|symbol| views::QuoteFailure {
                symbol,
                error: error.clone(),
            }));
            return Ok(views::RefreshQuotesView {
                updated: Vec::new(),
                failed,
            });
        }
    };
    failed.extend(errors);
    // A restore may have been staged while the network request was in flight.
    ensure_no_pending_restore(&state)?;
    Ok(persist_quotes(&state.conn(), quotes, failed))
}

fn persist_quotes(
    conn: &rusqlite::Connection,
    quotes: Vec<views::MarketQuote>,
    mut failed: Vec<views::QuoteFailure>,
) -> views::RefreshQuotesView {
    let mut updated = Vec::new();
    for quote in quotes {
        match store::upsert_market_quote(conn, &quote) {
            Ok(price) => updated.push(price),
            Err(error) => failed.push(views::QuoteFailure {
                symbol: quote.symbol,
                error: error.to_string(),
            }),
        }
    }
    views::RefreshQuotesView { updated, failed }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildView {
    pub events: usize,
    pub campaigns: usize,
    pub entries: usize,
    pub issues: Vec<String>,
}

#[tauri::command]
pub fn rebuild(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<RebuildView, String> {
    let account_id = account_or_default(account_id);
    let conn = state.conn();
    let derived = derive(&conn, &account_id)?;
    Ok(RebuildView {
        events: store::count_events(&conn, &account_id).map_err(|error| error.to_string())?,
        campaigns: derived.campaigns.len(),
        entries: derived.premium_entries.len(),
        issues: derived.check_invariants(),
    })
}

#[tauri::command]
pub fn backup_now(state: State<'_, AppState>, password: Option<String>) -> Result<String, String> {
    let directory = backups_dir(&state);
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let conn = state.conn();
    let path = match password.filter(|value| !value.is_empty()) {
        Some(password) => backup::create_encrypted(&conn, &directory, "wheel-", stamp, &password),
        None => backup::create(&conn, &directory, "wheel-", stamp),
    }
    .map_err(|error| format!("{error:#}"))?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn list_backups(state: State<'_, AppState>) -> Result<Vec<backup::BackupEntry>, String> {
    backup::list(&backups_dir(&state)).map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn validate_backup(
    state: State<'_, AppState>,
    file_name: String,
    password: Option<String>,
) -> Result<backup::BackupValidation, String> {
    backup::validate_with_password(
        &backups_dir(&state),
        &file_name,
        password.as_deref().filter(|value| !value.is_empty()),
    )
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn stage_restore(
    state: State<'_, AppState>,
    file_name: String,
    password: Option<String>,
) -> Result<restore::PendingRestore, String> {
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let conn = state.conn();
    restore::stage_with_password(
        &conn,
        &data_dir(&state),
        &file_name,
        stamp,
        password.as_deref().filter(|value| !value.is_empty()),
    )
    .map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportEvent {
    account_id: String,
    id: String,
    seq: u64,
    /// `YYYY-MM-DD`, same UTC date口径 as the SQLite rows.
    occurred_at: String,
    kind: String,
    symbol: String,
    expiry: Option<String>,
    strike: Option<f64>,
    right: Option<&'static str>,
    multiplier: Option<u32>,
    split_numerator: Option<u32>,
    split_denominator: Option<u32>,
    split_cash_in_lieu: Option<f64>,
    qty: u32,
    price: f64,
    fees: f64,
    amount: f64,
    note: String,
}

impl ExportEvent {
    fn from_event(event: Event) -> Self {
        let contract = event.contract;
        Self {
            account_id: event.account_id,
            id: event.id,
            seq: event.seq,
            occurred_at: store::format_date(event.occurred_at),
            kind: store::kind_to_str(event.kind).to_string(),
            symbol: event.symbol,
            expiry: contract
                .as_ref()
                .map(|contract| store::format_date(contract.expiry)),
            strike: contract.as_ref().map(|contract| contract.strike),
            right: contract.as_ref().map(|contract| match contract.right {
                Right::Put => "put",
                Right::Call => "call",
            }),
            multiplier: contract.as_ref().map(|contract| contract.multiplier),
            split_numerator: event.split.map(|terms| terms.numerator),
            split_denominator: event.split.map(|terms| terms.denominator),
            split_cash_in_lieu: event.split.and_then(|terms| terms.cash_in_lieu),
            qty: event.qty,
            price: event.price,
            fees: event.fees,
            amount: event.amount,
            note: event.note,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LedgerExport<'a> {
    format: &'a str,
    version: u32,
    app_version: &'a str,
    exported_at: String,
    accounts: Vec<AccountView>,
    settings: SettingsView,
    events: Vec<ExportEvent>,
    prices: Vec<views::PriceView>,
}

fn export_json_for(conn: &rusqlite::Connection) -> Result<String, String> {
    let accounts = store::list_accounts(conn).map_err(|error| error.to_string())?;
    // The accounts table is authoritative, but include any event-only account
    // ids as well so an export never silently drops rows.
    let mut account_ids: BTreeSet<String> =
        accounts.iter().map(|account| account.id.clone()).collect();
    {
        let mut statement = conn
            .prepare("SELECT DISTINCT account_id FROM events WHERE deleted_at IS NULL")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        for row in rows {
            account_ids.insert(row.map_err(|error| error.to_string())?);
        }
    }
    let mut events = Vec::new();
    for account_id in &account_ids {
        for event in store::list_events(conn, account_id).map_err(|error| error.to_string())? {
            events.push(ExportEvent::from_event(event));
        }
    }
    events.sort_by(|left, right| {
        left.occurred_at
            .cmp(&right.occurred_at)
            .then_with(|| left.account_id.cmp(&right.account_id))
            .then_with(|| left.seq.cmp(&right.seq))
    });
    let settings = store::get_settings(conn).map_err(|error| error.to_string())?;
    let document = LedgerExport {
        format: "wheel-export",
        version: 1,
        app_version: env!("CARGO_PKG_VERSION"),
        exported_at: time::OffsetDateTime::now_utc().to_string(),
        accounts: accounts.into_iter().map(AccountView::from).collect(),
        settings: settings_view(conn, settings)?,
        events,
        prices: store::list_prices(conn).map_err(|error| error.to_string())?,
    };
    serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
}

/// A portable, human-readable copy of every account's event log plus prices
/// and settings. Unlike a SQLite snapshot it is not a restorable backup.
#[tauri::command]
pub fn export_json(state: State<'_, AppState>) -> Result<String, String> {
    let conn = state.conn();
    export_json_for(&conn)
}

#[tauri::command]
pub fn restore_status(state: State<'_, AppState>) -> Result<restore::RestoreStatus, String> {
    restore::status(&data_dir(&state)).map_err(|error| format!("{error:#}"))
}

// ---------------------------------------------------------------------------
// WebDAV snapshot backup (v1)
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavDownload {
    pub validation: backup::BackupValidation,
    /// Local file in `backups/` that the subsequent stage command must use.
    pub local_file: String,
}

fn webdav_download_name(remote: &str, stamp: i128) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
    if remote.ends_with(".sqlite.enc") {
        format!("download-{stamp}-{suffix}.sqlite.enc")
    } else {
        format!("download-{stamp}-{suffix}.sqlite")
    }
}

#[tauri::command]
pub fn webdav_get_settings(
    state: State<'_, AppState>,
) -> Result<webdav::WebDavSettingsView, String> {
    let conn = state.conn();
    let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
    webdav::settings_view(&conn, &config).map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn webdav_save_settings(
    state: State<'_, AppState>,
    config: webdav::WebDavConfig,
    password: Option<String>,
    backup_password: Option<String>,
) -> Result<webdav::WebDavSettingsView, String> {
    config.validate().map_err(|error| format!("{error:#}"))?;
    let conn = state.conn();
    let previous = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
    let saved = webdav::save(&conn, &config).map_err(|error| format!("{error:#}"))?;
    if previous.configured()
        && (previous.url.trim() != saved.url || previous.username.trim() != saved.username)
    {
        // Never leave a credential behind for an address the user moved away from.
        webdav::forget_password(&previous);
    }
    match password {
        Some(value) if value.is_empty() => webdav::forget_password(&saved),
        Some(value) => {
            webdav::store_password(&saved, &value);
        }
        None => {}
    }
    if let Some(value) = backup_password {
        webdav::remember_backup_password(Some(&value));
    }
    webdav::settings_view(&conn, &saved).map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub async fn webdav_test(
    config: webdav::WebDavConfig,
    password: Option<String>,
) -> Result<webdav::ServerInfo, String> {
    config.validate().map_err(|error| format!("{error:#}"))?;
    let password =
        webdav::resolve_password(&config, password).map_err(|error| format!("{error:#}"))?;
    webdav::test(&config, &password)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub async fn webdav_list(
    state: State<'_, AppState>,
    server_password: Option<String>,
) -> Result<Vec<webdav::RemoteBackup>, String> {
    let (config, password) = {
        let conn = state.conn();
        let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
        config.validate().map_err(|error| format!("{error:#}"))?;
        let password = webdav::resolve_password(&config, server_password)
            .map_err(|error| format!("{error:#}"))?;
        (config, password)
    };
    webdav::list(&config, &password)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub async fn webdav_backup_now(
    state: State<'_, AppState>,
    server_password: Option<String>,
    backup_password: Option<String>,
) -> Result<webdav::UploadOutcome, String> {
    let (config, password, local) = {
        let conn = state.conn();
        let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
        config.validate().map_err(|error| format!("{error:#}"))?;
        let password = webdav::resolve_password(&config, server_password)
            .map_err(|error| format!("{error:#}"))?;
        let backup_password = backup_password.filter(|value| !value.is_empty());
        if config.encrypt && backup_password.is_none() {
            return Err("已开启加密上传：请填写备份密码（至少 8 位）。密码不会保存。".to_string());
        }
        let directory = backups_dir(&state);
        let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
        let path = match &backup_password {
            Some(secret) => backup::create_encrypted(&conn, &directory, "wheel-", stamp, secret),
            None => backup::create(&conn, &directory, "wheel-", stamp),
        }
        .map_err(|error| format!("{error:#}"))?;
        if let Some(secret) = &backup_password {
            // Automatic uploads reuse this password until the app exits.
            webdav::remember_backup_password(Some(secret));
        }
        (config, password, path)
    };

    webdav::begin().map_err(|error| error.to_string())?;
    let result = webdav::publish(&config, &password, &local, None).await;
    webdav::finish();
    let conn = state.conn();
    match result {
        Ok(outcome) => {
            let _ = webdav::clear_pending_upload(&conn);
            let _ = webdav::record_upload_success(&conn, &outcome.remote.file_name);
            Ok(outcome)
        }
        Err(error) => {
            let text = format!("{error:#}");
            // Keep the local snapshot queued for a retry on the next launch.
            let _ = webdav::record_pending_upload(&conn, &local);
            let _ = webdav::record_error(&conn, &text);
            Err(text)
        }
    }
}

#[tauri::command]
pub async fn webdav_restore(
    state: State<'_, AppState>,
    file_name: String,
    backup_password: Option<String>,
    server_password: Option<String>,
) -> Result<WebDavDownload, String> {
    ensure_no_pending_restore(&state)?;
    let (config, password) = {
        let conn = state.conn();
        let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
        config.validate().map_err(|error| format!("{error:#}"))?;
        let password = webdav::resolve_password(&config, server_password)
            .map_err(|error| format!("{error:#}"))?;
        (config, password)
    };
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let local_file = webdav_download_name(&file_name, stamp);
    let directory = backups_dir(&state);
    let target = directory.join(&local_file);

    webdav::begin().map_err(|error| error.to_string())?;
    let downloaded = webdav::download(&config, &password, &file_name, &target).await;
    webdav::finish();
    downloaded.map_err(|error| format!("{error:#}"))?;

    let backup_password = backup_password.filter(|value| !value.is_empty());
    let validation =
        backup::validate_with_password(&directory, &local_file, backup_password.as_deref())
            .map_err(|error| format!("{error:#}"))?;
    if !validation.valid {
        // A corrupt download must not linger as a restore candidate.
        let _ = std::fs::remove_file(&target);
    }
    Ok(WebDavDownload {
        validation,
        local_file,
    })
}

#[tauri::command]
pub fn webdav_stage_restore(
    state: State<'_, AppState>,
    file_name: String,
    password: Option<String>,
) -> Result<restore::PendingRestore, String> {
    ensure_no_pending_restore(&state)?;
    if !file_name.starts_with("download-") || !backup::is_safe_file_name(&file_name) {
        return Err("只能恢复刚从云端下载到本机的快照".to_string());
    }
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let conn = state.conn();
    restore::stage_with_password(
        &conn,
        &data_dir(&state),
        &file_name,
        stamp,
        password.as_deref().filter(|value| !value.is_empty()),
    )
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub async fn webdav_delete(
    state: State<'_, AppState>,
    file_name: String,
    server_password: Option<String>,
) -> Result<bool, String> {
    let (config, password) = {
        let conn = state.conn();
        let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
        config.validate().map_err(|error| format!("{error:#}"))?;
        let password = webdav::resolve_password(&config, server_password)
            .map_err(|error| format!("{error:#}"))?;
        (config, password)
    };
    webdav::delete(&config, &password, &file_name)
        .await
        .map_err(|error| format!("{error:#}"))?;
    Ok(true)
}

#[tauri::command]
pub fn webdav_status(state: State<'_, AppState>) -> Result<webdav::WebDavStatus, String> {
    let conn = state.conn();
    let config = webdav::load(&conn).map_err(|error| format!("{error:#}"))?;
    webdav::status(&conn, &config).map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> views::AppInfoView {
    views::AppInfoView {
        version: env!("CARGO_PKG_VERSION").to_string(),
        db_path: state.db_path.clone(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub broker: Option<String>,
    pub currency: String,
    pub created_at: String,
}

impl From<store::AccountRecord> for AccountView {
    fn from(account: store::AccountRecord) -> Self {
        Self {
            id: account.id,
            name: account.name,
            broker: account.broker,
            currency: account.currency,
            created_at: account.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountAdminView {
    pub id: String,
    pub name: String,
    pub broker: Option<String>,
    pub currency: String,
    pub created_at: String,
    pub archived_at: Option<String>,
    pub event_count: usize,
}

impl From<store::AccountRecord> for AccountAdminView {
    fn from(account: store::AccountRecord) -> Self {
        Self {
            id: account.id,
            name: account.name,
            broker: account.broker,
            currency: account.currency,
            created_at: account.created_at,
            archived_at: account.archived_at,
            event_count: account.event_count,
        }
    }
}

fn valid_account_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("账户名称不能为空。".to_string());
    }
    if name.chars().count() > 40 {
        return Err("账户名称不能超过 40 个字符。".to_string());
    }
    if name.chars().any(char::is_control) {
        return Err("账户名称不能包含换行或控制字符。".to_string());
    }
    Ok(name.to_string())
}

#[tauri::command]
pub fn list_accounts(state: State<'_, AppState>) -> Result<Vec<AccountAdminView>, String> {
    let conn = state.conn();
    store::list_accounts(&conn)
        .map(|accounts| accounts.into_iter().map(AccountAdminView::from).collect())
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
pub fn create_account(
    state: State<'_, AppState>,
    name: String,
) -> Result<AccountAdminView, String> {
    ensure_no_pending_restore(&state)?;
    let name = valid_account_name(&name)?;
    let conn = state.conn();
    if store::account_name_taken(&conn, &name, None).map_err(|error| error.to_string())? {
        return Err("已存在同名账户，请换一个名称。".to_string());
    }
    let count = store::list_accounts(&conn)
        .map_err(|error| error.to_string())?
        .len();
    if count >= 50 {
        return Err("账户数量已达上限 50 个。".to_string());
    }
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let mut id = format!("acct-{stamp}");
    let mut attempt = 0;
    while store::account_exists(&conn, &id).map_err(|error| error.to_string())? {
        attempt += 1;
        id = format!("acct-{stamp}-{attempt}");
    }
    let created_at = store::today().to_string();
    store::insert_account(&conn, &id, &name, &created_at).map_err(|error| format!("{error:#}"))?;
    Ok(AccountAdminView {
        id,
        name,
        broker: None,
        currency: "USD".to_string(),
        created_at,
        archived_at: None,
        event_count: 0,
    })
}

#[tauri::command]
pub fn rename_account(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> Result<AccountAdminView, String> {
    ensure_no_pending_restore(&state)?;
    let name = valid_account_name(&name)?;
    let conn = state.conn();
    if !store::account_exists(&conn, &account_id).map_err(|error| error.to_string())? {
        return Err("账户不存在。".to_string());
    }
    if store::account_name_taken(&conn, &name, Some(&account_id))
        .map_err(|error| error.to_string())?
    {
        return Err("已存在同名账户，请换一个名称。".to_string());
    }
    if !store::rename_account(&conn, &account_id, &name).map_err(|error| error.to_string())? {
        return Err("账户不存在。".to_string());
    }
    let account = store::account_record(&conn, &account_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "账户不存在。".to_string())?;
    Ok(account.into())
}

fn set_account_archived_for(
    conn: &rusqlite::Connection,
    account_id: &str,
    archived: bool,
) -> Result<AccountAdminView, String> {
    let account = store::account_record(conn, account_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "账户不存在。".to_string())?;
    if account.archived_at.is_some() == archived {
        return Ok(account.into());
    }
    if archived {
        let active = store::count_active_accounts(conn).map_err(|error| error.to_string())?;
        if active <= 1 {
            return Err("至少保留一个可用账户，不能归档最后一个账户。".to_string());
        }
    }
    store::set_account_archived(conn, account_id, archived).map_err(|error| error.to_string())?;
    store::account_record(conn, account_id)
        .map_err(|error| error.to_string())?
        .map(AccountAdminView::from)
        .ok_or_else(|| "账户不存在。".to_string())
}

#[tauri::command]
pub fn set_account_archived(
    state: State<'_, AppState>,
    account_id: String,
    archived: bool,
) -> Result<AccountAdminView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    set_account_archived_for(&conn, &account_id, archived)
}

fn delete_account_for(conn: &rusqlite::Connection, account_id: &str) -> Result<bool, String> {
    let account = store::account_record(conn, account_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "账户不存在。".to_string())?;
    if account.event_count > 0 {
        return Err(format!(
            "账户「{}」还有 {} 笔交易（含已撤销），不能删除；可先归档保留数据。",
            account.name, account.event_count
        ));
    }
    if account.archived_at.is_none() {
        let active = store::count_active_accounts(conn).map_err(|error| error.to_string())?;
        if active <= 1 {
            return Err("至少保留一个可用账户，不能删除最后一个账户。".to_string());
        }
    }
    if !store::delete_account(conn, account_id).map_err(|error| format!("{error:#}"))? {
        return Err("账户不存在。".to_string());
    }
    Ok(true)
}

#[tauri::command]
pub fn delete_account(state: State<'_, AppState>, account_id: String) -> Result<bool, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    delete_account_for(&conn, &account_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewReq {
    pub text: String,
    #[serde(default)]
    pub delimiter: Option<crate::import::Delimiter>,
    #[serde(default)]
    pub mapping: Option<crate::import::ColumnMapping>,
    #[serde(default)]
    pub has_header: Option<bool>,
    #[serde(default)]
    pub account_id: Option<String>,
    /// Optional broker preset id; selects broker header aliases when an
    /// explicit mapping is absent, and always selects broker-specific row
    /// parsing (for example Schwab).
    #[serde(default)]
    pub preset: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCommitRow {
    pub row_number: u32,
    pub event: crate::import::CandidateEvent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCommitReq {
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub allow_duplicates: bool,
    /// Replace the ledger's rows for the submitted symbols inside the
    /// statement's date range, instead of appending next to them.
    #[serde(default)]
    pub replace: bool,
    pub rows: Vec<ImportCommitRow>,
}

#[tauri::command]
pub fn import_preview(
    state: State<'_, AppState>,
    req: ImportPreviewReq,
) -> Result<crate::import::ImportPreview, String> {
    let conn = state.conn();
    preview_for(&conn, req)
}

fn preview_for(
    conn: &rusqlite::Connection,
    req: ImportPreviewReq,
) -> Result<crate::import::ImportPreview, String> {
    let delimiter = req
        .mapping
        .as_ref()
        .and_then(|mapping| mapping.delimiter)
        .or(req.delimiter);
    let has_header = req
        .mapping
        .as_ref()
        .and_then(|mapping| mapping.has_header)
        .or(req.has_header);
    let mut document = crate::import::parse_document(&req.text, delimiter, has_header)?;
    let columns = document.headers.len();
    let account = account_or_default(req.account_id.clone());
    let existing_events = store::list_events(conn, &account).map_err(|error| error.to_string())?;
    let existing: BTreeSet<String> = existing_events
        .iter()
        .map(crate::import::fingerprint_existing)
        .collect();
    // Assignment rows often arrive as stock trades only; knowing the open
    // contracts lets the preview upgrade them into assignment events.
    let open_options: Vec<crate::import::OpenOption> = derive(conn, &account)
        .map(|derived| {
            derived
                .positions
                .iter()
                .filter(|position| position.open_qty > 0)
                .map(|position| {
                    crate::import::OpenOption::from_contract(
                        &position.contract,
                        position.opened_at,
                        position.open_qty,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let preset = req
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let broker = crate::import::BrokerFormat::from_preset(preset);
    let (mapping, source) = match req.mapping {
        Some(mapping) => {
            crate::import::validate_mapping(&mapping, columns)?;
            (mapping, "manual")
        }
        None => {
            if preset.is_some() {
                let (mapping, warnings) =
                    crate::import::auto_map_with_preset(&document.headers, preset);
                document.warnings.extend(warnings);
                (mapping, "preset")
            } else {
                let key = crate::import::mapping_key(&document.signature);
                let saved = store::get_setting_value(conn, &key)
                    .map_err(|error| error.to_string())?
                    .and_then(|json| {
                        serde_json::from_str::<crate::import::ColumnMapping>(&json).ok()
                    })
                    .filter(|mapping| crate::import::validate_mapping(mapping, columns).is_ok());
                match saved {
                    Some(mapping) => (mapping, "saved"),
                    None => {
                        let (mapping, warnings) = crate::import::auto_map(&document.headers);
                        document.warnings.extend(warnings);
                        document.warnings.push(format!(
                            "已自动识别 {} 个字段；请确认列映射后再导入。",
                            mapping.fields.len()
                        ));
                        (mapping, "detected")
                    }
                }
            }
        }
    };

    let mut preview = crate::import::build_preview_with_positions(
        &document,
        mapping,
        source,
        &account,
        &existing,
        &open_options,
        broker,
    );
    preview.replacement = Some(crate::import::replacement_preview(
        &preview.rows,
        &existing_events,
    ));
    Ok(preview)
}

#[tauri::command]
pub fn import_commit(
    state: State<'_, AppState>,
    req: ImportCommitReq,
) -> Result<crate::import::ImportSummary, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    commit_for(&conn, req)
}

fn commit_for(
    conn: &rusqlite::Connection,
    req: ImportCommitReq,
) -> Result<crate::import::ImportSummary, String> {
    if req.rows.is_empty() {
        return Err("至少选择一行再导入".to_string());
    }
    if req.rows.len() > crate::import::MAX_ROWS {
        return Err(format!("单次导入不能超过 {} 行", crate::import::MAX_ROWS));
    }
    let account = account_or_default(req.account_id);
    let origin = crate::import::sanitize_origin(req.origin.as_deref().unwrap_or("CSV"));
    let mut rows = req.rows;
    // Reports are often newest-first; sequence order must follow trade dates so
    // replay sees the same history a manual entry would.
    rows.sort_by(|left, right| {
        left.event
            .date
            .cmp(&right.event.date)
            .then(left.row_number.cmp(&right.row_number))
    });

    let existing_events = store::list_events(conn, &account).map_err(|error| error.to_string())?;
    let existing: BTreeSet<String> = existing_events
        .iter()
        .map(crate::import::fingerprint_existing)
        .collect();
    // Replace mode owns the statement's symbols inside its date range, plus
    // every row for the contracts it names (whose manual dates may be wrong).
    let replace_scope = if req.replace {
        crate::import::ReplacementScope::from_candidates(rows.iter().map(|row| &row.event))
    } else {
        crate::import::ReplacementScope::default()
    };
    let replace_ids = replace_scope.targets(&existing_events);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut duplicates = 0usize;
    let mut requests = Vec::with_capacity(rows.len());

    for row in rows {
        let fingerprint = crate::import::fingerprint_candidate(&row.event, &account);
        let known = existing.contains(&fingerprint);
        let repeated = !seen.insert(fingerprint);
        if known || repeated {
            duplicates += 1;
            if repeated || (!req.allow_duplicates && !req.replace) {
                return Err(format!(
                    "第 {} 行与账本或本次导入中的记录重复；确认无误后请勾选允许重复导入。",
                    row.row_number
                ));
            }
        }
        let note = match row
            .event
            .note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty())
        {
            Some(note) => format!("导入:{origin} · {note}"),
            None => format!("导入:{origin}"),
        };
        requests.push(NewEventReq {
            account_id: Some(account.clone()),
            date: row.event.date,
            kind: row.event.kind,
            symbol: row.event.symbol,
            qty: row.event.qty,
            price: row.event.price,
            fees: row.event.fees,
            amount: row.event.amount,
            expiry: row.event.expiry,
            strike: row.event.strike,
            right: row.event.right,
            multiplier: Some(row.event.multiplier),
            split_numerator: None,
            split_denominator: None,
            split_cash_in_lieu: None,
            note: Some(note),
        });
    }

    let (event_ids, replaced) = if replace_ids.is_empty() {
        (append_requests(conn, requests)?, 0)
    } else {
        append_requests_replacing(conn, requests, &replace_ids).map_err(|error| {
            format!("替换导入失败，账本未改动：{error}。如果旧记录与账单日期范围外的交易相互依赖，请先手工处理后再试。")
        })?
    };
    let batch_id = event_ids.first().map(|id| format!("batch-{id}"));
    let mut batch_saved = false;
    if let Some(id) = &batch_id {
        let batch = crate::import::ImportBatch {
            id: id.clone(),
            account_id: account.clone(),
            origin: origin.clone(),
            note_prefix: format!("导入:{origin}"),
            created_at: time::OffsetDateTime::now_utc().to_string(),
            imported: event_ids.len(),
            event_ids: event_ids.clone(),
            replaced_event_ids: replace_ids,
            undone_at: None,
            undone_count: 0,
        };
        batch_saved = save_import_batch(conn, &batch).is_ok();
    }
    Ok(crate::import::ImportSummary {
        imported: event_ids.len(),
        event_ids,
        account_id: account,
        note_prefix: format!("导入:{origin}"),
        duplicate_count: duplicates,
        replaced,
        batch_id: if batch_saved { batch_id } else { None },
        batch_saved,
    })
}

const IMPORT_BATCH_KEY_PREFIX: &str = "importBatch:v1:";
const IMPORT_BATCH_INDEX_PREFIX: &str = "importBatchIndex:v1:";
const IMPORT_BATCH_LIST_LIMIT: usize = 50;

fn import_batch_key(id: &str) -> String {
    format!("{IMPORT_BATCH_KEY_PREFIX}{id}")
}

fn import_batch_index_key(account: &str) -> String {
    format!("{IMPORT_BATCH_INDEX_PREFIX}{account}")
}

fn batch_ids_from_setting(raw: Option<String>) -> Vec<String> {
    raw.and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default()
}

fn save_import_batch(
    conn: &rusqlite::Connection,
    batch: &crate::import::ImportBatch,
) -> Result<(), String> {
    let json = serde_json::to_string(batch).map_err(|error| error.to_string())?;
    store::set_setting_value(conn, &import_batch_key(&batch.id), &json)
        .map_err(|error| error.to_string())?;
    let index_key = import_batch_index_key(&batch.account_id);
    let mut ids = batch_ids_from_setting(
        store::get_setting_value(conn, &index_key).map_err(|error| error.to_string())?,
    );
    ids.retain(|id| id != &batch.id);
    ids.insert(0, batch.id.clone());
    ids.truncate(IMPORT_BATCH_LIST_LIMIT);
    let index = serde_json::to_string(&ids).map_err(|error| error.to_string())?;
    store::set_setting_value(conn, &index_key, &index).map_err(|error| error.to_string())?;
    Ok(())
}

fn load_import_batch(
    conn: &rusqlite::Connection,
    batch_id: &str,
) -> Result<Option<crate::import::ImportBatch>, String> {
    let raw = store::get_setting_value(conn, &import_batch_key(batch_id))
        .map_err(|error| error.to_string())?;
    match raw {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|error| format!("导入批次记录损坏：{error}")),
        None => Ok(None),
    }
}

fn batch_view(
    batch: &crate::import::ImportBatch,
    active_ids: &BTreeSet<String>,
) -> crate::import::ImportBatchView {
    crate::import::ImportBatchView {
        id: batch.id.clone(),
        origin: batch.origin.clone(),
        created_at: batch.created_at.clone(),
        imported: batch.imported,
        remaining: batch
            .event_ids
            .iter()
            .filter(|id| active_ids.contains(*id))
            .count(),
        replaced: batch.replaced_event_ids.len(),
        undone_at: batch.undone_at.clone(),
        undone_count: batch.undone_count,
    }
}

fn list_import_batches_for(
    conn: &rusqlite::Connection,
    account: &str,
) -> Result<Vec<crate::import::ImportBatchView>, String> {
    let ids = batch_ids_from_setting(
        store::get_setting_value(conn, &import_batch_index_key(account))
            .map_err(|error| error.to_string())?,
    );
    let active_ids: BTreeSet<String> = store::list_events(conn, account)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|event| event.id)
        .collect();
    let mut batches = Vec::new();
    for id in ids {
        let Some(batch) = load_import_batch(conn, &id)? else {
            continue;
        };
        if batch.account_id != account {
            continue;
        }
        batches.push(batch_view(&batch, &active_ids));
    }
    Ok(batches)
}

fn undo_import_batch_for(
    conn: &rusqlite::Connection,
    batch_id: &str,
) -> Result<crate::import::ImportBatchView, String> {
    let mut batch = load_import_batch(conn, batch_id)?
        .ok_or_else(|| "导入批次不存在或已被清理。".to_string())?;
    if batch.undone_at.is_some() {
        return Err("这组导入已经整批撤销。".to_string());
    }
    let active_ids: BTreeSet<String> = store::list_events(conn, &batch.account_id)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|event| event.id)
        .collect();
    let to_delete: Vec<String> = batch
        .event_ids
        .iter()
        .filter(|id| active_ids.contains(*id))
        .cloned()
        .collect();
    let deleted = if batch.replaced_event_ids.is_empty() {
        store::delete_events(conn, &to_delete).map_err(|error| {
            format!(
                "无法整批撤销：后续交易依赖这组导入的记录，请先撤销后面的平仓、卖出或拆股事件。（{error:#}）"
            )
        })?
    } else {
        // One transaction: remove this batch and bring back the rows it replaced.
        store::swap_events(conn, &to_delete, &batch.replaced_event_ids, &[])
            .map_err(|error| {
                format!(
                    "无法整批撤销并恢复被替换的旧记录：后续交易可能依赖这组导入的记录，请先撤销后面的平仓、卖出或拆股事件。（{error:#}）"
                )
            })?
            .0
    };
    batch.undone_at = Some(time::OffsetDateTime::now_utc().to_string());
    batch.undone_count = deleted;
    save_import_batch(conn, &batch)?;
    let remaining_ids: BTreeSet<String> = store::list_events(conn, &batch.account_id)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|event| event.id)
        .collect();
    Ok(batch_view(&batch, &remaining_ids))
}

#[tauri::command]
pub fn list_import_batches(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<crate::import::ImportBatchView>, String> {
    let conn = state.conn();
    list_import_batches_for(&conn, &account_or_default(account_id))
}

#[tauri::command]
pub fn undo_import_batch(
    state: State<'_, AppState>,
    batch_id: String,
) -> Result<crate::import::ImportBatchView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    undo_import_batch_for(&conn, &batch_id)
}

#[tauri::command]
pub fn import_presets() -> Vec<crate::import::BrokerPreset> {
    crate::import::presets().to_vec()
}

#[tauri::command]
pub fn import_save_mapping(
    state: State<'_, AppState>,
    signature: String,
    mapping: crate::import::ColumnMapping,
) -> Result<bool, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    save_mapping_for(&conn, &signature, mapping)
}

fn save_mapping_for(
    conn: &rusqlite::Connection,
    signature: &str,
    mapping: crate::import::ColumnMapping,
) -> Result<bool, String> {
    if !crate::import::is_valid_signature(signature) {
        return Err("无效的表头签名".to_string());
    }
    let columns = mapping
        .fields
        .values()
        .max()
        .map(|index| index + 1)
        .unwrap_or(0);
    crate::import::validate_mapping(&mapping, columns)?;
    let json = serde_json::to_string(&mapping).map_err(|error| error.to_string())?;
    store::set_setting_value(conn, &crate::import::mapping_key(signature), &json)
        .map_err(|error| error.to_string())?;
    Ok(true)
}

fn extraction_preview_for(
    conn: &rusqlite::Connection,
    extraction: crate::trade_text::Extraction,
    account_id: Option<String>,
    mapping_source: &str,
) -> Result<crate::import::ImportPreview, String> {
    let csv_req = ImportPreviewReq {
        text: extraction.csv.clone(),
        delimiter: Some(crate::import::Delimiter::Comma),
        mapping: Some(text_mapping()),
        has_header: Some(true),
        account_id,
        preset: None,
    };
    let mut preview = preview_for(conn, csv_req)?;
    let mut warnings = extraction.warnings;
    warnings.insert(
        0,
        format!(
            "已从{}识别 {} 笔交易，请核对后导入。",
            extraction.template,
            extraction.trades.len()
        ),
    );
    warnings.extend(preview.warnings);
    preview.warnings = warnings;
    preview.mapping_source = mapping_source.to_string();
    Ok(preview)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionImportReq {
    pub data: String,
    pub mime: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
}

/// Send one screenshot to the configured OpenAI-compatible vision endpoint,
/// then reuse the same preview path as CSV imports. The SQLite lock is
/// released while the network request is in flight.
#[tauri::command]
pub async fn vision_import_preview(
    state: State<'_, AppState>,
    req: VisionImportReq,
) -> Result<crate::import::ImportPreview, String> {
    let config = {
        let conn = state.conn();
        vision_config(&conn)?
    };
    let extraction = crate::vision::extract(&config, &req.data, &req.mime).await?;
    let source = req
        .source
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .chars()
                .filter(|ch| !ch.is_control())
                .take(120)
                .collect::<String>()
        });
    let conn = state.conn();
    let mut preview = extraction_preview_for(&conn, extraction, req.account_id, "vision")?;
    if let Some(source) = source {
        preview.warnings.insert(1, format!("来源截图：{source}"));
    }
    Ok(preview)
}

fn text_mapping() -> crate::import::ColumnMapping {
    use crate::import::{ColumnMapping, DateFormat, Delimiter, Field};
    let fields = std::collections::BTreeMap::from([
        (Field::Date, 0),
        (Field::Kind, 1),
        (Field::Symbol, 2),
        (Field::Qty, 3),
        (Field::Price, 4),
        (Field::Fees, 5),
        (Field::Expiry, 6),
        (Field::Strike, 7),
        (Field::Right, 8),
        (Field::Multiplier, 9),
        (Field::Note, 10),
    ]);
    ColumnMapping {
        fields,
        date_format: DateFormat::YearMonthDay,
        delimiter: Some(Delimiter::Comma),
        has_header: Some(true),
    }
}

// ---------------------------------------------------------------------------
// Option chain (P12). A chain snapshot is market data, never a ledger event:
// none of these commands append to the trading log.
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainSyncView {
    pub status: views::ChainStatusView,
    pub imported: usize,
    pub skipped: usize,
}

fn utc_stamp(now: OffsetDateTime) -> String {
    now.format(format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second]"
    ))
    .unwrap_or_else(|_| "1970-01-01 00:00:00".to_string())
}

fn chain_status_for(
    conn: &rusqlite::Connection,
    symbol: &str,
    now: OffsetDateTime,
) -> Result<views::ChainStatusView, String> {
    let Some(snapshot) = option_chain::snapshot(conn, symbol).map_err(|error| error.to_string())?
    else {
        return Ok(views::ChainStatusView {
            symbol: symbol.to_string(),
            source: String::new(),
            as_of: String::new(),
            fetched_at: String::new(),
            underlying: None,
            quote_count: 0,
            status: "missing".to_string(),
            notes: String::new(),
        });
    };
    let count = option_chain::quote_count(conn, symbol).map_err(|error| error.to_string())?;
    Ok(views::chain_status(Some(&snapshot), count, now))
}

/// Without `symbols`, report every symbol that has a stored chain.
#[tauri::command]
pub fn option_chain_status(
    state: State<'_, AppState>,
    symbols: Option<Vec<String>>,
) -> Result<Vec<views::ChainStatusView>, String> {
    let conn = state.conn();
    let now = OffsetDateTime::now_utc();
    let symbols: Vec<String> = match symbols {
        Some(list) => {
            let mut unique = BTreeSet::new();
            for symbol in list {
                unique.insert(crate::market::normalize_symbol(&symbol)?);
            }
            unique.into_iter().collect()
        }
        None => option_chain::list_snapshots(&conn)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|snapshot| snapshot.symbol)
            .collect(),
    };
    symbols
        .iter()
        .map(|symbol| chain_status_for(&conn, symbol, now))
        .collect()
}

/// Fetch a delayed chain and only replace the stored snapshot on success, so a
/// provider outage leaves the previous quotes readable.
#[tauri::command]
pub async fn fetch_option_chain(
    state: State<'_, AppState>,
    symbol: String,
    from: Option<String>,
    to: Option<String>,
) -> Result<ChainSyncView, String> {
    ensure_no_pending_restore(&state)?;
    let from = match from {
        Some(value) => store::parse_date(&value).map_err(|error| error.to_string())?,
        None => OffsetDateTime::now_utc().date(),
    };
    let to = match to {
        Some(value) => store::parse_date(&value).map_err(|error| error.to_string())?,
        None => from + time::Duration::days(90),
    };
    let fetch = options_market::fetch(&symbol, from, to).await?;
    // A restore may have been staged while the request was in flight.
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    option_chain::replace(&conn, &fetch.snapshot, &fetch.quotes)
        .map_err(|error| format!("{error:#}"))?;
    let now = OffsetDateTime::now_utc();
    let status = chain_status_for(&conn, &fetch.snapshot.symbol, now)?;
    Ok(ChainSyncView {
        status,
        imported: fetch.quotes.len(),
        skipped: 0,
    })
}

#[tauri::command]
pub fn option_chain_preview(text: String) -> Result<views::ChainImportPreviewView, String> {
    let outcome = option_chain::parse_text(&text).map_err(|error| format!("{error:#}"))?;
    Ok(views::chain_import_preview(outcome))
}

/// Commit pasted rows. Valid rows are written; rejected rows are counted and
/// shown in the import preview so the user can fix them before re-importing.
#[tauri::command]
pub fn option_chain_commit(
    state: State<'_, AppState>,
    symbol: String,
    text: String,
    source: Option<String>,
) -> Result<ChainSyncView, String> {
    ensure_no_pending_restore(&state)?;
    let symbol = crate::market::normalize_symbol(&symbol)?;
    let outcome = option_chain::parse_text(&text).map_err(|error| format!("{error:#}"))?;
    if outcome.rows.is_empty() {
        return Err("没有可导入的期权报价".to_string());
    }
    let imported = outcome.rows.len();
    let skipped = outcome.errors.len();
    let now = OffsetDateTime::now_utc();
    let snapshot = option_chain::ChainSnapshot {
        symbol: symbol.clone(),
        source: source.unwrap_or_else(|| "manual".to_string()),
        as_of: now.date().to_string(),
        fetched_at: utc_stamp(now),
        underlying: None,
        notes: format!("手工导入 {imported} 行，跳过 {skipped} 行"),
    };
    let quotes: Vec<option_chain::OptionQuote> = outcome
        .rows
        .into_iter()
        .map(|row| row.into_quote(&symbol))
        .collect();
    let conn = state.conn();
    option_chain::replace(&conn, &snapshot, &quotes).map_err(|error| format!("{error:#}"))?;
    let status = chain_status_for(&conn, &symbol, now)?;
    Ok(ChainSyncView {
        status,
        imported,
        skipped,
    })
}

#[tauri::command]
pub fn option_chain_quotes(
    state: State<'_, AppState>,
    symbol: String,
) -> Result<Vec<views::ChainQuoteView>, String> {
    let symbol = crate::market::normalize_symbol(&symbol)?;
    let conn = state.conn();
    let quotes = option_chain::quotes(&conn, &symbol).map_err(|error| error.to_string())?;
    Ok(quotes.iter().map(views::chain_quote_row).collect())
}

/// Read-only cost-reduction scan: projects strategies against the stored chain
/// and the current ledger. Writes no event and no snapshot.
#[tauri::command]
pub fn scan_cost_reduction(
    state: State<'_, AppState>,
    account_id: Option<String>,
    campaign_id: String,
    settings: Option<wheel_scan::ScanSettings>,
) -> Result<wheel_scan::ScanOutcome, String> {
    let account_id = account_or_default(account_id);
    let conn = state.conn();
    let derived = derive(&conn, &account_id)?;
    let symbol = derived
        .campaign(&campaign_id)
        .map(|campaign| campaign.symbol.clone())
        .ok_or_else(|| "找不到要扫描的战役".to_string())?;
    let prices = store::latest_prices(&conn).map_err(|error| error.to_string())?;
    let price = prices
        .get(&symbol)
        .copied()
        .ok_or_else(|| format!("{symbol} 缺少最新价格，请先更新行情"))?;
    let covered_shares = derived
        .positions_for(&campaign_id)
        .iter()
        .filter(|position| position.contract.right == Right::Call)
        .map(|position| {
            position
                .open_qty
                .saturating_mul(position.contract.multiplier)
        })
        .sum();
    let quotes = option_chain::quotes(&conn, &symbol)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|quote| wheel_scan::ChainQuote {
            expiry: quote.expiry,
            strike: quote.strike,
            right: quote.right,
            bid: quote.bid,
            ask: quote.ask,
            mark: quote.mark,
            iv: quote.iv,
            open_interest: quote.open_interest,
            volume: quote.volume,
            multiplier: quote.multiplier,
        })
        .collect();
    let now = OffsetDateTime::now_utc();
    let chain_stale = option_chain::snapshot(&conn, &symbol)
        .map_err(|error| error.to_string())?
        .map(|snapshot| views::chain_freshness(&snapshot.fetched_at, now) == "stale")
        .unwrap_or(false);
    let events = store::list_events(&conn, &account_id).map_err(|error| error.to_string())?;
    wheel_scan::scan(&wheel_scan::ScanInput {
        account_id,
        campaign_id,
        today: now.date(),
        price,
        cash: derived.account_cash,
        cash_tracked: derived.cash_deposits > 0.0 || derived.cash_withdrawals > 0.0,
        covered_shares,
        chain_stale,
        events,
        ledger_settings: derived.settings,
        quotes,
        settings: settings.unwrap_or_default(),
    })
    .map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// P1: today's actions and watchlist cash-secured-put scan
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn todos(state: State<'_, AppState>) -> Result<insights::TodoView, String> {
    let conn = state.conn();
    let rules = insights::load_rules(&conn).map_err(|error| format!("{error:#}"))?;
    let items = insights::build_with(&conn, rules).map_err(|error| format!("{error:#}"))?;
    Ok(insights::TodoView {
        as_of: store::today().to_string(),
        rules,
        items,
    })
}

#[tauri::command]
pub fn set_alert_rules(
    state: State<'_, AppState>,
    rules: insights::AlertRules,
) -> Result<insights::AlertRules, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    insights::save_rules(&conn, rules).map_err(|error| format!("{error:#}"))
}

// ---------------------------------------------------------------------------
// P2: first-run onboarding and demo account
// ---------------------------------------------------------------------------

const ONBOARDING_KEY: &str = "onboardingDone";
const DEMO_ACCOUNT_PREFIX: &str = "demo-";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnboardingStatusView {
    /// True only before the guide is completed and the ledger is still empty.
    pub needed: bool,
    pub has_events: bool,
    pub account_count: usize,
    pub demo_account_id: Option<String>,
}

#[tauri::command]
pub fn onboarding_status(state: State<'_, AppState>) -> Result<OnboardingStatusView, String> {
    onboarding_status_for(&state.conn())
}

fn onboarding_status_for(conn: &rusqlite::Connection) -> Result<OnboardingStatusView, String> {
    let accounts = store::list_accounts(conn).map_err(|error| format!("{error:#}"))?;
    let mut events = 0;
    let mut active_accounts = 0;
    let mut demo_account_id = None;
    for account in &accounts {
        if account.archived_at.is_some() {
            continue;
        }
        active_accounts += 1;
        events += store::count_events(conn, &account.id).map_err(|error| format!("{error:#}"))?;
        if account.id.starts_with(DEMO_ACCOUNT_PREFIX) {
            demo_account_id = Some(account.id.clone());
        }
    }
    let done = store::get_setting_value(conn, ONBOARDING_KEY)
        .map_err(|error| format!("{error:#}"))?
        .is_some_and(|value| value == "true");
    Ok(OnboardingStatusView {
        needed: !done && events == 0,
        has_events: events > 0,
        account_count: active_accounts,
        demo_account_id,
    })
}

#[tauri::command]
pub fn complete_onboarding(state: State<'_, AppState>) -> Result<bool, String> {
    ensure_no_pending_restore(&state)?;
    store::set_setting_value(&state.conn(), ONBOARDING_KEY, "true")
        .map_err(|error| format!("{error:#}"))?;
    Ok(true)
}

#[tauri::command]
pub fn create_demo_account(state: State<'_, AppState>) -> Result<String, String> {
    ensure_no_pending_restore(&state)?;
    create_demo_account_for(&state.conn())
}

/// Seed a readable demo: a deposit, one open CSP, one closed put, shares,
/// a dividend and account-level fee/interest. Reuses the normal write path so
/// the same replay validation applies to demo history.
fn create_demo_account_for(conn: &rusqlite::Connection) -> Result<String, String> {
    if let Some(existing) = store::list_accounts(conn)
        .map_err(|error| format!("{error:#}"))?
        .into_iter()
        .find(|account| account.id.starts_with(DEMO_ACCOUNT_PREFIX))
    {
        return Ok(existing.id);
    }
    let today = store::today();
    let id = format!(
        "{DEMO_ACCOUNT_PREFIX}{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    );
    store::insert_account(conn, &id, "演示账户", &today.to_string())
        .map_err(|error| format!("{error:#}"))?;

    let closed = wheel_core::OptionContract::new(
        "AAPL",
        today - time::Duration::days(14),
        175.0,
        Right::Put,
    );
    let open = wheel_core::OptionContract::new(
        "AAPL",
        today + time::Duration::days(21),
        185.0,
        Right::Put,
    );
    let event = |seq: u64, suffix: &str| format!("{id}-{suffix}-{seq}");
    let events = vec![
        Event::cash_deposit(
            &id,
            &event(1, "deposit"),
            1,
            today - time::Duration::days(120),
            50_000.0,
        )
        .note("演示：期初入金"),
        Event::buy_shares(
            &id,
            &event(2, "buy"),
            2,
            today - time::Duration::days(110),
            "AAPL",
            100,
            180.0,
            1.0,
        )
        .note("演示：买入 100 股"),
        Event::sell_option(
            &id,
            &event(3, "open-old"),
            3,
            today - time::Duration::days(75),
            closed.clone(),
            1,
            2.8,
            1.0,
        ),
        Event::close_option(
            &id,
            &event(4, "close-old"),
            4,
            today - time::Duration::days(30),
            closed,
            1,
            0.9,
            1.0,
        ),
        Event::sell_option(
            &id,
            &event(5, "open-live"),
            5,
            today - time::Duration::days(40),
            open,
            1,
            4.2,
            1.0,
        ),
        Event::dividend(
            &id,
            &event(6, "dividend"),
            6,
            today - time::Duration::days(10),
            "AAPL",
            0.25,
            100,
        ),
        Event::fee(
            &id,
            &event(7, "fee"),
            7,
            today - time::Duration::days(5),
            "",
            2.0,
        )
        .note("演示：账户级费用"),
        Event::interest(
            &id,
            &event(8, "interest"),
            8,
            today - time::Duration::days(3),
            1.5,
        )
        .note("演示：利息收入"),
    ];
    store::insert_events(conn, &events).map_err(|error| format!("{error:#}"))?;
    store::upsert_price(conn, "AAPL", today, 190.0).map_err(|error| format!("{error:#}"))?;
    store::set_setting_value(conn, ONBOARDING_KEY, "true").map_err(|error| format!("{error:#}"))?;
    Ok(id)
}

const WATCHLIST_KEY: &str = "watchlist";
const WATCHLIST_LIMIT: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct WatchlistView {
    pub symbols: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchlistSymbolView {
    pub symbol: String,
    pub price: Option<f64>,
    /// `fresh` / `stale` / `missing`.
    pub chain_status: String,
    pub error: Option<String>,
    pub outcome: Option<wheel_scan::WatchlistOutcome>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchlistScanView {
    pub as_of: String,
    pub account_id: String,
    pub account_name: String,
    pub cash: Option<f64>,
    pub cash_tracked: bool,
    pub symbols: Vec<WatchlistSymbolView>,
}

fn load_watchlist(conn: &rusqlite::Connection) -> Result<WatchlistView, String> {
    let Some(raw) =
        store::get_setting_value(conn, WATCHLIST_KEY).map_err(|error| error.to_string())?
    else {
        return Ok(WatchlistView::default());
    };
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

fn normalize_watchlist(symbols: Vec<String>) -> Result<Vec<String>, String> {
    let mut unique = Vec::new();
    for symbol in symbols {
        if symbol.trim().is_empty() {
            continue;
        }
        let symbol = crate::market::normalize_symbol(&symbol)?;
        if !unique.contains(&symbol) {
            unique.push(symbol);
        }
    }
    if unique.len() > WATCHLIST_LIMIT {
        return Err(format!("观察名单最多 {WATCHLIST_LIMIT} 个标的"));
    }
    Ok(unique)
}

fn save_watchlist(
    conn: &rusqlite::Connection,
    symbols: Vec<String>,
) -> Result<WatchlistView, String> {
    let view = WatchlistView {
        symbols: normalize_watchlist(symbols)?,
    };
    let raw = serde_json::to_string(&view).map_err(|error| error.to_string())?;
    store::set_setting_value(conn, WATCHLIST_KEY, &raw).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command]
pub fn get_watchlist(state: State<'_, AppState>) -> Result<WatchlistView, String> {
    let conn = state.conn();
    load_watchlist(&conn)
}

#[tauri::command]
pub fn set_watchlist(
    state: State<'_, AppState>,
    symbols: Vec<String>,
) -> Result<WatchlistView, String> {
    ensure_no_pending_restore(&state)?;
    let conn = state.conn();
    save_watchlist(&conn, symbols)
}

fn scan_quote(quote: option_chain::OptionQuote) -> wheel_scan::ChainQuote {
    wheel_scan::ChainQuote {
        expiry: quote.expiry,
        strike: quote.strike,
        right: quote.right,
        bid: quote.bid,
        ask: quote.ask,
        mark: quote.mark,
        iv: quote.iv,
        open_interest: quote.open_interest,
        volume: quote.volume,
        multiplier: quote.multiplier,
    }
}

fn scan_watchlist_for(
    conn: &rusqlite::Connection,
    account_id: &str,
    settings: wheel_scan::ScanSettings,
) -> Result<WatchlistScanView, String> {
    let watchlist = load_watchlist(conn)?;
    let derived = derive(conn, account_id)?;
    let account_name = store::list_accounts(conn)
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|account| account.id == account_id)
        .map(|account| account.name)
        .unwrap_or_else(|| account_id.to_string());
    let prices = store::latest_prices(conn).map_err(|error| error.to_string())?;
    let now = OffsetDateTime::now_utc();
    let today = now.date();
    let cash_tracked = derived.cash_deposits > 0.0 || derived.cash_withdrawals > 0.0;
    // A margin balance is not a balance the scan can secure puts with; it falls
    // back to the single-contract sizing hint with its warning flag.
    let cash = (cash_tracked && derived.account_cash > 0.0).then_some(derived.account_cash);

    let mut rows = Vec::new();
    for symbol in &watchlist.symbols {
        let snapshot = option_chain::snapshot(conn, symbol).map_err(|error| error.to_string())?;
        let chain_status = match &snapshot {
            Some(snapshot) => views::chain_freshness(&snapshot.fetched_at, now).to_string(),
            None => "missing".to_string(),
        };
        let price = prices.get(symbol).copied();
        let quotes: Vec<wheel_scan::ChainQuote> = if snapshot.is_some() {
            option_chain::quotes(conn, symbol)
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(scan_quote)
                .collect()
        } else {
            Vec::new()
        };
        let error = if snapshot.is_none() {
            Some("尚未导入期权链".to_string())
        } else if price.is_none() {
            Some("缺少最新价格".to_string())
        } else {
            None
        };
        let outcome = price.map(|price| {
            wheel_scan::scan_watchlist(&wheel_scan::WatchlistInput {
                symbol: symbol.clone(),
                today,
                price,
                cash,
                chain_stale: chain_status == "stale",
                quotes: &quotes,
                settings,
            })
        });
        rows.push(WatchlistSymbolView {
            symbol: symbol.clone(),
            price,
            chain_status,
            error,
            outcome,
        });
    }

    Ok(WatchlistScanView {
        as_of: today.to_string(),
        account_id: account_id.to_string(),
        account_name,
        cash,
        cash_tracked,
        symbols: rows,
    })
}

#[tauri::command]
pub fn scan_watchlist(
    state: State<'_, AppState>,
    account_id: Option<String>,
    settings: Option<wheel_scan::ScanSettings>,
) -> Result<WatchlistScanView, String> {
    let account_id = account_or_default(account_id);
    let conn = state.conn();
    scan_watchlist_for(&conn, &account_id, settings.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_core::OptionContract;

    fn request() -> NewEventReq {
        serde_json::from_value(serde_json::json!({
            "date": "2026-01-02", "kind": "option_open_short", "symbol": " aapl ",
            "qty": 1, "price": 2.0, "expiry": "2026-02-20", "strike": 150.0, "right": "P"
        }))
        .unwrap()
    }
    fn db() -> rusqlite::Connection {
        store::open(std::path::Path::new(":memory:")).unwrap()
    }

    fn date() -> time::Date {
        store::parse_date("2026-01-02").unwrap()
    }

    fn chain_fixture(
        conn: &rusqlite::Connection,
        symbol: &str,
        expiry: time::Date,
        strike: f64,
        right: Right,
        mark: Option<f64>,
    ) {
        let snapshot = option_chain::ChainSnapshot {
            symbol: symbol.to_string(),
            source: "nasdaq".to_string(),
            as_of: "2020-01-01 00:00:00".to_string(),
            fetched_at: "2020-01-01 00:00:00".to_string(),
            underlying: None,
            notes: String::new(),
        };
        let quote = option_chain::OptionQuote {
            symbol: symbol.to_string(),
            expiry,
            strike,
            right,
            bid: None,
            ask: None,
            last: None,
            mark,
            iv: None,
            delta: None,
            gamma: None,
            theta: None,
            vega: None,
            open_interest: None,
            volume: None,
            multiplier: 100,
        };
        option_chain::replace(conn, &snapshot, &[quote]).unwrap();
    }

    #[test]
    fn account_names_are_trimmed_and_validated() {
        assert_eq!(valid_account_name("  长期账户 ").unwrap(), "长期账户");
        assert!(valid_account_name("   ").is_err());
        assert!(valid_account_name(&"x".repeat(41)).is_err());
        assert!(valid_account_name("line\nbreak").is_err());
        assert!(valid_account_name(&"账".repeat(41)).is_err());
    }

    #[test]
    fn accounts_archive_and_only_empty_ones_can_be_deleted() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_account(&conn, "second", "长期账户", "2026-11-04").unwrap();
        store::insert_account(&conn, "third", "备用账户", "2026-11-04").unwrap();

        let archived = set_account_archived_for(&conn, "second", true).unwrap();
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.event_count, 0);
        assert!(set_account_archived_for(&conn, "main", true).is_ok());
        assert!(set_account_archived_for(&conn, "third", true).is_err());
        assert!(set_account_archived_for(&conn, "missing", true).is_err());

        let restored = set_account_archived_for(&conn, "second", false).unwrap();
        assert!(restored.archived_at.is_none());
        set_account_archived_for(&conn, "main", false).unwrap();

        store::insert_event(
            &conn,
            &Event::buy_shares("second", "second-buy", 1, date(), "AAPL", 10, 150.0, 0.0),
        )
        .unwrap();
        let failure = delete_account_for(&conn, "second").unwrap_err();
        assert!(failure.contains("还有 1 笔交易"));
        assert!(delete_account_for(&conn, "missing").is_err());

        assert!(delete_account_for(&conn, "main").unwrap());
        assert!(delete_account_for(&conn, "third").unwrap());
        let failure = delete_account_for(&conn, "second").unwrap_err();
        assert!(failure.contains("还有 1 笔交易"));

        let only = db();
        store::ensure_account(&only, "main", "默认账户").unwrap();
        let failure = delete_account_for(&only, "main").unwrap_err();
        assert!(failure.contains("至少保留一个可用账户"));
    }

    #[test]
    fn monthly_income_buckets_realized_income_and_isolates_accounts() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        let contract = OptionContract::new("AAPL", at("2026-02-20"), 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, at("2026-01-02"), "AAPL", 100, 150.0, 0.0),
                Event::sell_option(
                    "main",
                    "sto",
                    2,
                    at("2026-01-05"),
                    contract.clone(),
                    1,
                    2.0,
                    1.0,
                ),
                Event::dividend("main", "div", 3, at("2026-01-10"), "AAPL", 1.0, 100),
                Event::fee("main", "fee", 4, at("2026-01-20"), "AAPL", 5.0),
                Event::close_option("main", "btc", 5, at("2026-02-20"), contract, 1, 0.5, 1.0),
                Event::adjustment("main", "adj", 6, at("2026-02-25"), "AAPL", 20.0),
                Event::buy_shares(
                    "other",
                    "other-buy",
                    1,
                    at("2026-03-01"),
                    "MSFT",
                    10,
                    300.0,
                    0.0,
                ),
                Event::dividend("other", "other-div", 2, at("2026-03-10"), "MSFT", 2.0, 10),
            ],
        )
        .unwrap();

        let report = monthly_income_for(&conn, "main").unwrap();
        assert_eq!(
            report
                .months
                .iter()
                .map(|month| month.month.as_str())
                .collect::<Vec<_>>(),
            vec!["2026-01", "2026-02"]
        );
        let january = &report.months[0];
        assert_eq!(january.premium, 0.0);
        assert_eq!(january.dividends, 100.0);
        assert_eq!(january.fees, 5.0);
        assert_eq!(january.adjustments, 0.0);
        assert_eq!(january.total, 95.0);
        assert_eq!(january.cumulative, 95.0);
        assert_eq!(january.closed_entries, 0);
        let february = &report.months[1];
        assert_eq!(february.premium, 148.0);
        assert_eq!(february.adjustments, 20.0);
        assert_eq!(february.total, 168.0);
        assert_eq!(february.cumulative, 263.0);
        assert_eq!(february.closed_entries, 1);
        assert_eq!(report.total.total, 263.0);
        assert_eq!(report.total.closed_entries, 1);
        assert_eq!(report.total.month_count, 2);

        let other = monthly_income_for(&conn, "other").unwrap();
        assert_eq!(other.months.len(), 1);
        assert_eq!(other.months[0].month, "2026-03");
        assert_eq!(other.months[0].dividends, 20.0);

        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(wire["months"][1]["closedEntries"], 1);
        assert_eq!(wire["months"][1]["cumulative"], 263.0);
        assert_eq!(wire["total"]["monthCount"], 2);
    }

    #[test]
    fn annual_report_groups_realized_pnl_by_year_month_and_symbol() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        let contract = OptionContract::new("AAPL", at("2026-02-20"), 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, at("2025-12-01"), "AAPL", 100, 150.0, 0.0),
                Event::sell_option(
                    "main",
                    "sto",
                    2,
                    at("2025-12-05"),
                    contract.clone(),
                    1,
                    2.0,
                    1.0,
                ),
                Event::close_option("main", "btc", 3, at("2026-01-10"), contract, 1, 0.5, 1.0),
                Event::dividend("main", "div", 4, at("2026-02-15"), "AAPL", 1.0, 100),
                Event::fee("main", "fee", 5, at("2026-02-20"), "AAPL", 5.0),
                Event::adjustment("main", "adj", 6, at("2026-02-25"), "AAPL", 20.0),
                Event::sell_shares("main", "sell", 7, at("2026-03-10"), "AAPL", 40, 160.0, 0.0),
                Event::buy_shares(
                    "main",
                    "msft-buy",
                    8,
                    at("2025-12-20"),
                    "MSFT",
                    10,
                    300.0,
                    0.0,
                ),
                Event::dividend("main", "msft-div", 9, at("2025-12-28"), "MSFT", 2.0, 10),
                Event::sell_shares(
                    "main",
                    "msft-sell",
                    10,
                    at("2025-12-30"),
                    "MSFT",
                    10,
                    310.0,
                    0.0,
                ),
                Event::buy_shares(
                    "main",
                    "msft-buy-2",
                    12,
                    at("2026-03-01"),
                    "MSFT",
                    10,
                    300.0,
                    0.0,
                ),
                Event::fee("main", "msft-fee", 11, at("2026-03-15"), "MSFT", 50.0),
                Event::buy_shares(
                    "other",
                    "tsla-buy",
                    1,
                    at("2025-12-01"),
                    "TSLA",
                    1,
                    100.0,
                    0.0,
                ),
                Event::dividend("other", "tsla-div", 2, at("2025-12-31"), "TSLA", 7.0, 1),
            ],
        )
        .unwrap();

        let report = annual_report_for(&conn, "main").unwrap();
        assert_eq!(report.available_years, vec![2025, 2026]);

        let first = &report.years[0];
        assert_eq!(first.year, 2025);
        assert_eq!(first.months.len(), 1);
        let december = &first.months[0];
        assert_eq!(december.month, "2025-12");
        assert_eq!(december.premium, 0.0);
        assert_eq!(december.share_pnl, 100.0);
        assert_eq!(december.dividends, 20.0);
        assert_eq!(december.total, 120.0);
        assert_eq!(december.cumulative, 120.0);
        assert_eq!(december.closed_entries, 0);
        assert_eq!(december.share_events, 1);
        assert_eq!(first.symbols.len(), 1);
        assert_eq!(first.symbols[0].symbol, "MSFT");
        assert_eq!(first.symbols[0].total, 120.0);

        let second = &report.years[1];
        assert_eq!(second.year, 2026);
        assert_eq!(
            second
                .months
                .iter()
                .map(|month| month.month.as_str())
                .collect::<Vec<_>>(),
            vec!["2026-01", "2026-02", "2026-03"]
        );
        let january = &second.months[0];
        assert_eq!(january.premium, 148.0);
        assert_eq!(january.total, 148.0);
        assert_eq!(january.cumulative, 148.0);
        assert_eq!(january.closed_entries, 1);
        let february = &second.months[1];
        assert_eq!(february.dividends, 100.0);
        assert_eq!(february.fees, 5.0);
        assert_eq!(february.adjustments, 20.0);
        assert_eq!(february.total, 115.0);
        assert_eq!(february.cumulative, 263.0);
        let march = &second.months[2];
        assert_eq!(march.share_pnl, 400.0);
        assert_eq!(march.fees, 50.0);
        assert_eq!(march.total, 350.0);
        assert_eq!(march.cumulative, 613.0);
        assert_eq!(march.share_events, 1);

        assert_eq!(second.total.premium, 148.0);
        assert_eq!(second.total.share_pnl, 400.0);
        assert_eq!(second.total.dividends, 100.0);
        assert_eq!(second.total.fees, 55.0);
        assert_eq!(second.total.adjustments, 20.0);
        assert_eq!(second.total.total, 613.0);
        assert_eq!(second.total.closed_entries, 1);
        assert_eq!(second.total.share_events, 1);
        assert_eq!(
            second
                .symbols
                .iter()
                .map(|symbol| symbol.symbol.as_str())
                .collect::<Vec<_>>(),
            vec!["AAPL", "MSFT"]
        );
        assert_eq!(second.symbols[0].total, 663.0);
        assert_eq!(second.symbols[1].total, -50.0);

        let other = annual_report_for(&conn, "other").unwrap();
        assert_eq!(other.available_years, vec![2025]);
        assert_eq!(other.years[0].months[0].dividends, 7.0);
        assert_eq!(other.years[0].symbols[0].symbol, "TSLA");

        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(wire["availableYears"], serde_json::json!([2025, 2026]));
        assert_eq!(wire["years"][1]["total"]["sharePnl"], 400.0);
        assert_eq!(wire["years"][1]["months"][2]["shareEvents"], 1);
    }

    #[test]
    fn annual_report_books_call_assignment_and_excludes_put_assignment_share_pnl() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        let call = OptionContract::new("AAPL", at("2026-01-16"), 160.0, Right::Call);
        let put = OptionContract::new("MSFT", at("2027-02-19"), 50.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, at("2026-01-02"), "AAPL", 100, 100.0, 0.0),
                Event::sell_option(
                    "main",
                    "call-sto",
                    2,
                    at("2026-01-05"),
                    call.clone(),
                    1,
                    1.0,
                    0.0,
                ),
                Event::assign_option("main", "call-assign", 3, at("2026-01-20"), call, 1, 0.0),
                Event::sell_option(
                    "main",
                    "put-sto",
                    4,
                    at("2027-02-02"),
                    put.clone(),
                    1,
                    2.0,
                    0.0,
                ),
                Event::assign_option("main", "put-assign", 5, at("2027-02-20"), put, 1, 0.0),
            ],
        )
        .unwrap();

        let report = annual_report_for(&conn, "main").unwrap();
        assert_eq!(report.available_years, vec![2026, 2027]);
        let january = &report.years[0].months[0];
        assert_eq!(january.premium, 100.0);
        assert_eq!(january.share_pnl, 6000.0);
        assert_eq!(january.total, 6100.0);
        assert_eq!(january.closed_entries, 1);
        assert_eq!(january.share_events, 1);

        let february = &report.years[1].months[0];
        assert_eq!(february.month, "2027-02");
        assert_eq!(february.premium, 200.0);
        assert_eq!(february.share_pnl, 0.0);
        assert_eq!(february.share_events, 0);
        assert_eq!(february.total, 200.0);

        let derived = derive(&conn, "main").unwrap();
        let closed: f64 = derived
            .campaigns
            .iter()
            .filter_map(|campaign| campaign.realized_pnl)
            .sum();
        assert_eq!(closed, report.years[0].total.total);
    }

    #[test]
    fn annual_report_counts_split_cash_in_lieu_as_share_pnl() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, at("2026-01-02"), "AAPL", 101, 50.0, 0.0),
                Event::stock_split(
                    "main",
                    "split",
                    2,
                    at("2026-02-01"),
                    "AAPL",
                    1,
                    10,
                    Some(12.5),
                ),
            ],
        )
        .unwrap();

        let report = annual_report_for(&conn, "main").unwrap();
        assert_eq!(report.available_years, vec![2026]);
        let year = &report.years[0];
        assert_eq!(year.months.len(), 1);
        assert_eq!(year.months[0].month, "2026-02");
        assert!((year.months[0].share_pnl + 37.5).abs() < 1e-9);
        assert_eq!(year.months[0].share_events, 1);
        assert!((year.months[0].total + 37.5).abs() < 1e-9);
        assert!((year.total.share_pnl + 37.5).abs() < 1e-9);
        assert_eq!(year.symbols[0].symbol, "AAPL");
    }

    #[test]
    fn annual_report_is_empty_without_realized_activity() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        let contract = OptionContract::new("AAPL", at("2026-02-20"), 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[Event::sell_option(
                "main",
                "sto",
                1,
                at("2026-01-05"),
                contract,
                1,
                2.0,
                1.0,
            )],
        )
        .unwrap();

        let report = annual_report_for(&conn, "main").unwrap();
        assert!(report.available_years.is_empty());
        assert!(report.years.is_empty());
    }

    #[test]
    fn json_export_contains_every_account_event_prices_and_settings() {
        let conn = db();
        store::ensure_account(&conn, "main", "Test").unwrap();
        let at = |value: &str| store::parse_date(value).unwrap();
        let contract = OptionContract::new("AAPL", at("2026-02-20"), 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::sell_option("main", "sto", 1, at("2026-01-05"), contract, 1, 2.0, 1.0),
                Event::buy_shares(
                    "other",
                    "orphan-buy",
                    1,
                    at("2026-01-10"),
                    "MSFT",
                    10,
                    300.0,
                    0.0,
                ),
            ],
        )
        .unwrap();
        store::upsert_price(&conn, "AAPL", at("2026-01-02"), 150.0).unwrap();

        let document: serde_json::Value =
            serde_json::from_str(&export_json_for(&conn).unwrap()).unwrap();
        assert_eq!(document["format"], "wheel-export");
        assert_eq!(document["version"], 1);
        assert_eq!(document["accounts"].as_array().unwrap().len(), 1);
        let events = document["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["accountId"], "main");
        assert_eq!(events[0]["occurredAt"], "2026-01-05");
        assert_eq!(events[0]["kind"], "option_open_short");
        assert_eq!(events[0]["expiry"], "2026-02-20");
        assert_eq!(events[0]["right"], "put");
        assert_eq!(events[0]["strike"], 150.0);
        assert_eq!(events[1]["accountId"], "other");
        assert_eq!(events[1]["kind"], "shares_buy");
        assert_eq!(events[1]["qty"], 10);
        assert_eq!(document["prices"][0]["symbol"], "AAPL");
        assert!(document["settings"]["includeDividendsInCost"].is_boolean());
        assert!(document["settings"]["autoBackupKeep"].is_number());
    }

    #[test]
    fn pending_restore_blocks_every_write_path_guard() {
        let data_dir = std::env::temp_dir().join(format!(
            "wheel-commands-pending-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(crate::restore::restore_dir(&data_dir)).unwrap();
        let state = AppState {
            conn: std::sync::Mutex::new(db()),
            db_path: data_dir.join("wheel.db").to_string_lossy().into_owned(),
            data_dir: data_dir.to_string_lossy().into_owned(),
        };
        assert!(ensure_no_pending_restore(&state).is_ok());
        std::fs::write(
            crate::restore::restore_dir(&data_dir).join("pending.json"),
            br#"{"version":1,"backupFile":"a.sqlite","safetyFile":"pre-restore-1.sqlite","requestedAt":"2026-01-02 00:00:00"}"#,
        )
        .unwrap();
        let error = ensure_no_pending_restore(&state).unwrap_err();
        assert!(error.contains("已安排恢复"), "unexpected error: {error}");
        assert!(error.contains("重启应用"), "unexpected error: {error}");
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[test]
    fn update_event_corrects_price_and_rejects_missing_records() {
        let conn = db();
        let ids = append_requests(&conn, vec![request()]).unwrap();
        let mut corrected = request();
        corrected.price = 2.75;
        corrected.note = Some("修正权利金".to_string());
        assert_eq!(update_event_for(&conn, &ids[0], corrected).unwrap(), ids[0]);
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events[0].price, 2.75);
        assert_eq!(events[0].note, "修正权利金");
        assert_eq!(events[0].seq, 1);
        let failure = update_event_for(&conn, "missing", request()).unwrap_err();
        assert!(failure.contains("不存在或已撤销"));
    }

    #[test]
    fn first_record_saves_and_sequences_survive_undo_and_new_accounts() {
        let conn = db();
        let ids = append_requests(&conn, vec![request()]).unwrap();
        assert_eq!(store::list_events(&conn, "main").unwrap()[0].seq, 1);
        assert!(store::delete_event(&conn, &ids[0]).unwrap());
        append_requests(&conn, vec![request()]).unwrap();
        assert_eq!(store::list_events(&conn, "main").unwrap()[0].seq, 2);
        let mut other = request();
        other.account_id = Some("other".into());
        append_requests(&conn, vec![other]).unwrap();
        assert_eq!(store::list_events(&conn, "other").unwrap()[0].seq, 1);
    }

    #[test]
    fn first_batch_assigns_consecutive_sequences_in_empty_ledger() {
        let conn = db();
        let ids = append_requests(&conn, vec![request(), request()]).unwrap();
        assert_eq!(ids.len(), 2);
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(
            events.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(store::next_seq(&conn, "main").unwrap(), 3);
    }

    #[test]
    fn refresh_persists_good_quotes_and_reports_bad_rows_individually() {
        let conn = db();
        let quote = |symbol: &str, price| views::MarketQuote {
            symbol: symbol.into(),
            name: "Example".into(),
            price,
            previous_close: None,
            change_percent: None,
            quoted_at: "2026-01-02 16:00:00".into(),
            source: crate::market::SOURCE.into(),
            currency: "USD".into(),
        };
        let response = persist_quotes(
            &conn,
            vec![quote("AAPL", 155.0), quote("MSFT", 0.0)],
            vec![views::QuoteFailure {
                symbol: "MISSING".into(),
                error: "missing quote".into(),
            }],
        );
        assert_eq!(response.updated.len(), 1);
        assert_eq!(response.failed.len(), 2);
        assert_eq!(store::latest_prices(&conn).unwrap()["AAPL"], 155.0);
        assert!(!store::latest_prices(&conn).unwrap().contains_key("MSFT"));
        let wire = serde_json::to_value(response).unwrap();
        assert_eq!(wire["updated"][0]["quotedAt"], "2026-01-02 16:00:00");
        assert_eq!(wire["updated"][0]["source"], "腾讯财经");
        assert_eq!(wire["failed"][1]["symbol"], "MSFT");
        let wire = serde_json::to_value(quote("AAPL", 155.0)).unwrap();
        assert_eq!(wire["previousClose"], serde_json::Value::Null);
        assert_eq!(wire["changePercent"], serde_json::Value::Null);
    }

    #[test]
    fn settings_replay_changes_cost_tracks_and_chart_but_preserves_a() {
        let conn = db();
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, date(), "AAPL", 100, 150.0, 0.0),
                Event::dividend("main", "dividend", 2, date(), "AAPL", 2.0, 100),
            ],
        )
        .unwrap();
        let before = campaign_detail_for(&conn, "main", "main#c0")
            .unwrap()
            .campaign;
        assert_eq!(before.cost_a, Some(150.0));
        assert_eq!(before.cost_b, Some(150.0));
        assert_eq!(before.cost_c, Some(150.0));
        store::set_settings(&conn, true).unwrap();
        let after = campaign_detail_for(&conn, "main", "main#c0")
            .unwrap()
            .campaign;
        assert_eq!(after.cost_a, before.cost_a);
        assert_eq!(after.cost_b, Some(148.0));
        assert_eq!(after.cost_c, Some(148.0));
        assert_eq!(after.cost_points[0].cost_a, before.cost_points[0].cost_a);
        assert_eq!(after.cost_points[0].cost_b, 148.0);
        assert_eq!(after.cost_points[0].cost_c, 148.0);
        assert!(
            derive(&conn, "main")
                .unwrap()
                .settings
                .include_dividends_in_cost
        );
        for invalid in [
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::Value::Null,
        ] {
            assert!(serde_json::from_value::<SettingsView>(serde_json::json!({
                "includeDividendsInCost": invalid
            }))
            .is_err());
        }
        assert_eq!(
            serde_json::to_value(SettingsView {
                include_dividends_in_cost: true,
                reminder_lead_days: 7,
                auto_backup_enabled: true,
                auto_backup_keep: 7,
                system_notifications_enabled: false,
                close_to_tray: false,
                alert_rules: insights::AlertRules::default(),
            })
            .unwrap(),
            serde_json::json!({
                "includeDividendsInCost": true,
                "reminderLeadDays": 7,
                "autoBackupEnabled": true,
                "autoBackupKeep": 7,
                "systemNotificationsEnabled": false,
                "closeToTray": false,
                "alertRules": {
                    "alertsEnabled": true,
                    "expiryDays": 7,
                    "profitTargetPct": 30.0,
                    "deepItmPct": 5.0,
                    "belowCostPct": 0.0
                }
            })
        );
    }

    #[test]
    fn timeline_uses_event_ownership_at_same_day_campaign_boundary() {
        let conn = db();
        let events = vec![
            Event::buy_shares("main", "buy-old", 1, date(), "AAPL", 100, 100.0, 0.0),
            Event::dividend("main", "div-old", 2, date(), "AAPL", 1.0, 100),
            Event::fee("main", "fee-old", 3, date(), "AAPL", 2.0),
            Event::adjustment("main", "adjust-old", 4, date(), "AAPL", 3.0),
            Event::sell_shares("main", "close-old", 5, date(), "AAPL", 100, 110.0, 0.0),
            Event::buy_shares("main", "buy-new", 6, date(), "AAPL", 100, 120.0, 0.0),
            Event::dividend("main", "div-new", 7, date(), "AAPL", 1.0, 100),
            Event::fee("main", "fee-new", 8, date(), "AAPL", 2.0),
            Event::adjustment("main", "adjust-new", 9, date(), "AAPL", -3.0),
        ];
        store::insert_events(&conn, &events).unwrap();
        let old = campaign_detail_for(&conn, "main", "main#c0").unwrap();
        let new = campaign_detail_for(&conn, "main", "main#c1").unwrap();
        assert_eq!(
            old.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["buy-old", "div-old", "fee-old", "adjust-old", "close-old"]
        );
        assert_eq!(
            new.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["buy-new", "div-new", "fee-new", "adjust-new"]
        );
        let wire = serde_json::to_value(old).unwrap();
        assert_eq!(wire["events"][4]["seq"], 5);
        assert_eq!(wire["callScenarios"], serde_json::json!([]));
    }

    #[test]
    fn call_projections_match_committed_assignment_and_do_not_write() {
        for partial in [false, true] {
            let conn = db();
            let shares = if partial { 300 } else { 100 };
            let expiry = store::parse_date("2026-02-20").unwrap();
            let prior = OptionContract::new("AAPL", expiry, 80.0, Right::Put);
            let mut call = OptionContract::new("AAPL", expiry, 110.0, Right::Call);
            call.multiplier = 50;
            let other = OptionContract::new("AAPL", expiry, 120.0, Right::Call);
            let mut events = vec![
                Event::sell_option("main", "prior-open", 1, date(), prior.clone(), 1, 2.0, 1.0),
                Event::expire_option("main", "prior-expire", 2, date(), prior, 1),
                Event::buy_shares("main", "buy", 3, date(), "AAPL", shares + 20, 100.0, 2.0),
                Event::sell_shares("main", "prior-sale", 4, date(), "AAPL", 20, 120.0, 1.0),
                Event::dividend("main", "div", 5, date(), "AAPL", 0.5, shares),
                Event::fee("main", "fee", 6, date(), "AAPL", 3.0),
                Event::sell_option("main", "call", 7, date(), call.clone(), 2, 2.0, 1.0),
            ];
            if partial {
                events.push(Event::sell_option(
                    "main",
                    "other",
                    8,
                    date(),
                    other.clone(),
                    1,
                    3.0,
                    2.0,
                ));
            }
            // Exercise both a future expiry and historical activity after expiry.
            let last_date =
                store::parse_date(if partial { "2026-03-01" } else { "2026-01-03" }).unwrap();
            let assignment_at = last_date.max(expiry);
            events.push(Event::adjustment(
                "main", "adjust", 9, last_date, "AAPL", 7.0,
            ));
            store::insert_events(&conn, &events).unwrap();
            store::set_settings(&conn, true).unwrap();
            let before = store::list_events(&conn, "main").unwrap();
            let changes = conn.total_changes();
            let next_seq = store::next_seq(&conn, "main").unwrap();
            let detail = campaign_detail_for(&conn, "main", "main#c0").unwrap();
            assert_eq!(detail.call_scenarios.len(), if partial { 2 } else { 1 });
            assert_eq!(conn.total_changes(), changes);
            assert_eq!(store::next_seq(&conn, "main").unwrap(), next_seq);
            assert_eq!(store::list_events(&conn, "main").unwrap(), before);
            for scenario in &detail.call_scenarios {
                let contract = if scenario.contract == call.display() {
                    call.clone()
                } else {
                    other.clone()
                };
                let mut committed = before.clone();
                committed.push(Event::assign_option(
                    "main",
                    "real-assignment",
                    next_seq,
                    assignment_at,
                    contract.clone(),
                    scenario.qty,
                    0.0,
                ));
                // Commit each scenario independently in a copy of the original database.
                let actual_db = db();
                store::insert_events(&actual_db, &committed).unwrap();
                store::set_settings(&actual_db, true).unwrap();
                let actual = derive(&actual_db, "main").unwrap();
                let campaign = actual.campaign("main#c0").unwrap();
                assert_eq!(scenario.shares_sold, scenario.qty * contract.multiplier);
                assert_eq!(
                    scenario.sale_proceeds,
                    contract.strike * f64::from(scenario.shares_sold)
                );
                assert_eq!(scenario.assignment_fees, 0.0);
                assert_eq!(scenario.share_pnl, campaign.share_pnl);
                assert_eq!(scenario.premium_realized, campaign.premium_realized);
                assert_eq!(scenario.dividends, campaign.dividends);
                assert_eq!(scenario.adjustments, campaign.adjustments);
                assert_eq!(
                    scenario.realized_total,
                    campaign.share_pnl
                        + campaign.premium_realized
                        + campaign.dividends
                        + campaign.adjustments
                );
                assert_eq!(scenario.remaining_shares, campaign.shares);
                assert_eq!(
                    scenario.remaining_contracts,
                    actual
                        .positions_for("main#c0")
                        .iter()
                        .map(|p| p.open_qty)
                        .sum::<u32>()
                );
                assert_eq!(scenario.closes_campaign, !campaign.is_active());
                assert_eq!(scenario.closes_campaign, !partial);
                assert_eq!(scenario.adjustments, 4.0);
                if !partial {
                    assert_eq!(scenario.premium_realized, 398.0);
                    assert_eq!(Some(scenario.realized_total), campaign.realized_pnl);
                    assert_eq!(campaign.ended_at, Some(assignment_at));
                } else {
                    assert!(campaign.premium_open > 0.0);
                    assert_ne!(scenario.realized_total, campaign.cash_flow);
                }
                let wire = serde_json::to_value(scenario).unwrap();
                assert!(wire.get("sharesSold").is_some());
                assert!(wire.get("realizedTotal").is_some());
            }
        }
    }

    #[test]
    fn invalid_assignment_fails_detail_without_writes_or_partial_scenarios() {
        let conn = db();
        let expiry = store::parse_date("2026-02-20").unwrap();
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "buy", 1, date(), "AAPL", 100, 100.0, 0.0),
                Event::sell_option(
                    "main",
                    "covered",
                    2,
                    date(),
                    OptionContract::new("AAPL", expiry, 110.0, Right::Call),
                    1,
                    2.0,
                    0.0,
                ),
                Event::sell_option(
                    "main",
                    "uncovered",
                    3,
                    date(),
                    OptionContract::new("AAPL", expiry, 120.0, Right::Call),
                    2,
                    2.0,
                    0.0,
                ),
            ],
        )
        .unwrap();
        let changes = conn.total_changes();
        assert!(campaign_detail_for(&conn, "main", "main#c0")
            .err()
            .unwrap()
            .contains("只有 100 股"));
        assert_eq!(conn.total_changes(), changes);
        assert_eq!(store::count_events(&conn, "main").unwrap(), 3);
    }

    #[test]
    fn request_rejects_invalid_right_and_numeric_fields() {
        let mut req = request();
        req.right = Some("anything".into());
        assert!(build_event(&req, "main", "id", 1).is_err());
        for value in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
            let mut req = request();
            req.strike = Some(value);
            assert!(build_event(&req, "main", "id", 1).is_err());
        }
        for value in [f64::NAN, f64::INFINITY, -1.0] {
            let mut req = request();
            req.price = value;
            assert!(build_event(&req, "main", "id", 1).is_err());
            let mut req = request();
            req.fees = value;
            assert!(build_event(&req, "main", "id", 1).is_err());
        }
        let mut req = request();
        req.amount = f64::NAN;
        assert!(build_event(&req, "main", "id", 1).is_err());
        let mut req = request();
        req.qty = 0;
        assert!(build_event(&req, "main", "id", 1).is_err());
        let mut req = request();
        req.expiry = None;
        assert!(build_event(&req, "main", "id", 1).is_err());
    }
    #[test]
    fn fee_and_adjustment_do_not_require_quantity() {
        for kind in ["fee", "adjustment"] {
            let mut req = request();
            req.kind = kind.into();
            req.qty = 0;
            req.amount = 10.0;
            req.expiry = None;
            req.strike = None;
            req.right = None;
            assert!(build_event(&req, "main", "id", 1).is_ok());
        }
    }
    #[test]
    fn event_view_serializes_frontend_camel_case_fields() {
        let event = build_event(&request(), "main", "id", 1).unwrap();
        let value = serde_json::to_value(event_view(event)).unwrap();
        assert_eq!(value["accountId"], "main");
        assert_eq!(value["symbol"], "AAPL");
        assert_eq!(value["kind"], "option_open_short");
        assert_eq!(value["date"], "2026-01-02");
        assert_eq!(value["right"], "P");
        assert_eq!(value["strike"], 150.0);
        assert_eq!(value["cashFlow"], 0.0);
        assert!(value.get("account_id").is_none());
    }

    #[test]
    fn event_view_carries_replay_cash_flow() {
        let event = build_event(&request(), "main", "id", 1).unwrap();
        let value = serde_json::to_value(views::event_view_with_cash(event, -19_501.0)).unwrap();
        assert_eq!(value["cashFlow"], -19_501.0);
    }

    fn import_request(text: &str) -> ImportPreviewReq {
        serde_json::from_value(serde_json::json!({
            "text": text,
            "fileName": "broker.csv"
        }))
        .unwrap()
    }

    fn commit_rows(preview: &crate::import::ImportPreview) -> Vec<ImportCommitRow> {
        preview
            .rows
            .iter()
            .filter_map(|row| {
                row.event.clone().map(|event| ImportCommitRow {
                    row_number: row.row_number,
                    event,
                })
            })
            .collect()
    }

    fn commit_request(rows: Vec<ImportCommitRow>, allow_duplicates: bool) -> ImportCommitReq {
        ImportCommitReq {
            account_id: None,
            origin: Some("broker.csv".to_string()),
            allow_duplicates,
            replace: false,
            rows,
        }
    }

    #[test]
    fn import_preview_is_read_only_and_serializes_camel_case() {
        let conn = db();
        let before = store::next_seq(&conn, "main").unwrap();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,卖出开仓,AAPL,1,2.00,1.00,2026-02-20,150,P\n",
            ),
        )
        .unwrap();
        assert_eq!(preview.counts.total, 1);
        assert_eq!(preview.counts.selected, 1);
        assert_eq!(
            preview.rows[0].event.as_ref().unwrap().kind,
            "option_open_short"
        );
        assert_eq!(preview.mapping_source, "detected");
        assert!(store::list_events(&conn, "main").unwrap().is_empty());
        assert_eq!(store::next_seq(&conn, "main").unwrap(), before);

        let value = serde_json::to_value(&preview).unwrap();
        assert!(value["rows"][0].get("rowNumber").is_some());
        assert!(value["rows"][0].get("row_number").is_none());
        assert!(value.get("mappingSource").is_some());
    }

    #[test]
    fn firstrade_preview_and_commit_replay_the_assignment() {
        let conn = db();
        let text = "日期,交易类别,数量,说明,代号,账户类别,价格,金额\n\
            2026-10-02,卖出,-1,PUT TEST 11/20/26 55 OPEN,TEST261120P00055000,融资,1.98,197.97\n\
            2026-11-05,买进,100,TEST ETF 1 ASSIGNED,TEST,融资,55,\"-5,500.00\"\n";
        let preview = preview_for(&conn, import_request(text)).unwrap();
        assert_eq!(preview.counts.error, 0);
        assert_eq!(preview.counts.selected, 2);
        assert_eq!(
            preview.rows[1].event.as_ref().unwrap().kind,
            "option_assign"
        );

        let summary = commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        assert_eq!(summary.imported, 2);
        let events = store::list_events(&conn, "main").unwrap();
        assert!(events.iter().any(|event| matches!(
            event.kind,
            EventKind::Option(wheel_core::OptionAction::Assign)
        )));

        let derived = derive(&conn, "main").unwrap();
        assert!(derived.positions.is_empty());
        assert_eq!(derived.campaigns.len(), 1);
        assert_eq!(derived.campaigns[0].shares, 100);
        assert_eq!(derived.campaigns[0].cost_total, 5_500.0);
    }

    const SCHWAB_STATEMENT: &str = r#""Date","Action","Symbol","Description","Quantity","Price","Fees & Comm","Amount"
"12/17/2026","Buy to Close","SOXL 12/24/2026 25.00 P","PUT DRXN SEMICN BULL 3X $25 EXP 12/24/26","1","$0.26","$0.66","-$26.66"
"12/03/2026","Buy to Close","SOXL 12/24/2026 17.00 P","PUT DRXN SEMICN BULL 3X $17 EXP 12/24/26","1","$0.16","$0.66","-$16.66"
"11/24/2026","Sell to Open","SOXL 12/24/2026 17.00 P","PUT DRXN SEMICN BULL 3X $17 EXP 12/24/26","1","$1.48","$0.66","$147.34"
"11/23/2026","Sell to Open","SOXL 01/21/2028 120.00 C","CALL DRXN SEMICN BULL 3X$120 EXP 01/21/28","1","$10.60","$0.68","$1059.32"
"11/23/2026 as of 11/20/2026","Assigned","SOXL 11/20/2026 60.00 P","PUT DRXN SEMICN BULL 3X $60 EXP 11/20/26","1","","",""
"11/23/2026 as of 11/20/2026","Buy","SOXL","DIREXION DAILY SEMICONDUCTOR BULL 3X SHARES","100","$60.00","","-$6000.00"
"11/20/2026","Sell to Open","SOXL 12/24/2026 25.00 P","PUT DRXN SEMICN BULL 3X $25 EXP 12/24/26","1","$2.23","$0.66","$222.34"
"11/20/2026","Sell to Open","SOXL 01/21/2028 100.00 C","CALL DRXN SEMICN BULL 3X$100 EXP 01/21/28","1","$11.21","$0.68","$1120.32"
"11/20/2026 as of 11/19/2026","Assigned","SOXL 11/20/2026 75.00 P","PUT DRXN SEMICN BULL 3X $75 EXP 11/20/26","1","","",""
"11/20/2026 as of 11/19/2026","Buy","SOXL","DIREXION DAILY SEMICONDUCTOR BULL 3X SHARES","100","$75.00","","-$7500.00"
"10/15/2026","Sell to Open","SOXL 11/20/2026 60.00 P","PUT DRXN SEMICN BULL 3X $60 EXP 11/20/26","1","$1.80","$0.66","$179.34"
"10/05/2026","Buy to Close","SOXL 10/23/2026 75.00 P","PUT DRXN SEMICN BULL 3X $75 EXP 10/23/26","1","$0.23","$0.66","-$23.66"
"10/05/2026","Sell to Open","SOXL 11/20/2026 75.00 P","PUT DRXN SEMICN BULL 3X $75 EXP 11/20/26","1","$1.54","$0.66","$153.34"
"09/21/2026","Sell to Open","SOXL 10/23/2026 75.00 P","PUT DRXN SEMICN BULL 3X $75 EXP 10/23/26","1","$1.25","$0.66","$124.34"
"#;

    fn schwab_import_request(extra: serde_json::Value) -> ImportPreviewReq {
        let mut value = serde_json::json!({ "text": SCHWAB_STATEMENT, "preset": "schwab" });
        if let (Some(target), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            for (key, item) in extra {
                target.insert(key.clone(), item.clone());
            }
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn schwab_preview_and_commit_replay_assignments_once() {
        let conn = db();
        let preview = preview_for(&conn, schwab_import_request(serde_json::json!({}))).unwrap();
        assert_eq!(preview.mapping_source, "preset");
        assert_eq!(preview.counts.total, 14);
        assert_eq!(preview.counts.error, 0);
        assert_eq!(preview.counts.warning, 0);
        assert_eq!(preview.counts.duplicate, 2);
        assert_eq!(preview.counts.selected, 12);

        let mapping = serde_json::to_value(&preview.mapping).unwrap();
        let manual = preview_for(
            &conn,
            schwab_import_request(serde_json::json!({ "mapping": mapping })),
        )
        .unwrap();
        assert_eq!(manual.mapping_source, "manual");
        assert_eq!(manual.counts.error, 0);
        assert_eq!(manual.counts.duplicate, 2);

        let selected: Vec<ImportCommitRow> = preview
            .rows
            .iter()
            .filter(|row| row.selected_by_default)
            .filter_map(|row| {
                row.event.clone().map(|event| ImportCommitRow {
                    row_number: row.row_number,
                    event,
                })
            })
            .collect();
        assert_eq!(selected.len(), 12);
        let summary = commit_for(&conn, commit_request(selected, false)).unwrap();
        assert_eq!(summary.imported, 12);

        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events.len(), 12);
        assert!(!events
            .iter()
            .any(|event| store::kind_to_str(event.kind) == "shares_buy"));

        let derived = derive(&conn, "main").unwrap();
        assert_eq!(derived.campaigns.len(), 1);
        assert_eq!(derived.campaigns[0].shares, 200);
        assert!((derived.campaigns[0].cost_total - 13_500.0).abs() < 1e-9);
        let mut open: Vec<(f64, String)> = derived
            .positions
            .iter()
            .map(|position| {
                (
                    position.contract.strike,
                    position.contract.right.as_str().to_string(),
                )
            })
            .collect();
        open.sort_by(|left, right| left.0.partial_cmp(&right.0).unwrap());
        assert_eq!(
            open,
            vec![(100.0, "C".to_string()), (120.0, "C".to_string())]
        );
    }

    #[test]
    fn import_preview_reuses_saved_mapping_for_same_header_signature() {
        let conn = db();
        let text = "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                    2026-01-02,卖出开仓,AAPL,1,2.00,1.00,2026-02-20,150,P\n";
        let first = preview_for(&conn, import_request(text)).unwrap();
        assert_eq!(first.mapping_source, "detected");
        save_mapping_for(&conn, &first.signature, first.mapping.clone()).unwrap();
        let second = preview_for(&conn, import_request(text)).unwrap();
        assert_eq!(second.mapping_source, "saved");
        assert_eq!(second.mapping, first.mapping);
    }

    #[test]
    fn import_commit_prefixes_origin_and_writes_all_rows() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,Sell to Open,AAPL,1,2.00,1.00,2026-02-20,150,P\n\
                 2026-01-03,Sell to Open,MSFT,1,3.00,1.00,2026-02-20,400,P\n",
            ),
        )
        .unwrap();
        let summary = commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        assert_eq!(summary.imported, 2);
        assert_eq!(summary.duplicate_count, 0);
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events.len(), 2);
        assert!(events
            .iter()
            .all(|event| event.note.starts_with("导入:broker.csv")));
    }

    #[test]
    fn import_commit_records_batch_and_undo_removes_whole_batch() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n\
                 2026-01-03,Sell to Open,MSFT,1,3.00,0,2026-02-20,400,P\n",
            ),
        )
        .unwrap();
        let summary = commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        assert!(summary.batch_saved);
        let batch_id = summary.batch_id.expect("batch id");
        let batches = list_import_batches_for(&conn, "main").unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].id, batch_id);
        assert_eq!(batches[0].imported, 2);
        assert_eq!(batches[0].remaining, 2);

        let undone = undo_import_batch_for(&conn, &batch_id).unwrap();
        assert_eq!(undone.undone_count, 2);
        assert!(undone.undone_at.is_some());
        assert_eq!(undone.remaining, 0);
        assert!(store::list_events(&conn, "main").unwrap().is_empty());
        let after = list_import_batches_for(&conn, "main").unwrap();
        assert_eq!(after[0].remaining, 0);
        assert!(undo_import_batch_for(&conn, &batch_id)
            .unwrap_err()
            .contains("已经整批撤销"));
    }

    #[test]
    fn import_replace_previews_swaps_and_restores_manual_rows() {
        let conn = db();
        store::insert_event(
            &conn,
            &Event::buy_shares("main", "manual", 1, date(), "AAPL", 100, 150.0, 0.0),
        )
        .unwrap();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用\n\
                 2026-01-02,买入,AAPL,100,151.00,0\n",
            ),
        )
        .unwrap();
        let replacement = preview.replacement.as_ref().expect("replacement preview");
        assert_eq!(replacement.symbols, vec!["AAPL".to_string()]);
        assert_eq!(replacement.date_from.as_deref(), Some("2026-01-02"));
        assert_eq!(replacement.date_to.as_deref(), Some("2026-01-02"));
        assert_eq!(replacement.events.len(), 1);
        assert_eq!(replacement.events[0].id, "manual");

        let mut req = commit_request(commit_rows(&preview), false);
        req.replace = true;
        let summary = commit_for(&conn, req).unwrap();
        assert_eq!((summary.imported, summary.replaced), (1, 1));
        let batch_id = summary.batch_id.expect("batch id");
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].price, 151.0);

        let undone = undo_import_batch_for(&conn, &batch_id).unwrap();
        assert_eq!((undone.undone_count, undone.replaced), (1, 1));
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, "manual");
        assert_eq!(events[0].price, 150.0);
    }

    #[test]
    fn import_replace_accepts_rows_that_match_the_existing_ledger() {
        let conn = db();
        store::insert_event(
            &conn,
            &Event::buy_shares("main", "manual", 1, date(), "AAPL", 100, 150.0, 0.0),
        )
        .unwrap();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用\n\
                 2026-01-02,买入,AAPL,100,150.00,0\n",
            ),
        )
        .unwrap();
        let mut req = commit_request(commit_rows(&preview), false);
        req.replace = true;
        let summary = commit_for(&conn, req).unwrap();
        assert_eq!((summary.imported, summary.replaced), (1, 1));
        assert_eq!(store::list_events(&conn, "main").unwrap().len(), 1);
    }

    #[test]
    fn import_replace_removes_wrong_dated_rows_for_statement_contracts() {
        let conn = db();
        let contract = OptionContract::new(
            "DRAM",
            store::parse_date("2026-12-04").unwrap(),
            50.0,
            Right::Call,
        );
        store::insert_event(
            &conn,
            &Event::sell_option(
                "main",
                "old-open",
                1,
                store::parse_date("2026-11-06").unwrap(),
                contract.clone(),
                1,
                0.57,
                0.03,
            ),
        )
        .unwrap();
        store::insert_event(
            &conn,
            &Event::close_option(
                "main",
                "old-close",
                2,
                store::parse_date("2026-12-06").unwrap(),
                contract,
                1,
                0.04,
                0.01,
            ),
        )
        .unwrap();
        // Same symbol, a different contract and outside the range: keep it.
        store::insert_event(
            &conn,
            &Event::sell_option(
                "main",
                "older-unrelated",
                3,
                store::parse_date("2025-01-10").unwrap(),
                OptionContract::new(
                    "DRAM",
                    store::parse_date("2027-01-15").unwrap(),
                    60.0,
                    Right::Call,
                ),
                1,
                1.0,
                0.0,
            ),
        )
        .unwrap();

        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-11-06,Sell to Open,DRAM,1,0.57,0.03,2026-12-04,50,C\n\
                 2026-11-20,Buy to Close,DRAM,1,0.04,0.01,2026-12-04,50,C\n",
            ),
        )
        .unwrap();
        let replacement = preview.replacement.as_ref().expect("replacement preview");
        assert_eq!(replacement.events.len(), 2);
        assert!(replacement
            .events
            .iter()
            .any(|event| event.id == "old-close"));

        let mut req = commit_request(commit_rows(&preview), false);
        req.replace = true;
        let summary = commit_for(&conn, req).unwrap();
        assert_eq!((summary.imported, summary.replaced), (2, 2));
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|event| event.id != "old-close"));
        assert!(events.iter().any(|event| event.id == "older-unrelated"));
    }

    #[test]
    fn import_batch_undo_refuses_when_later_events_depend_on_it() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n",
            ),
        )
        .unwrap();
        let summary = commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        let batch_id = summary.batch_id.expect("batch id");
        let seq = store::next_seq(&conn, "main").unwrap();
        store::insert_event(
            &conn,
            &Event::close_option(
                "main",
                "later-close",
                seq,
                date(),
                OptionContract::new(
                    "AAPL",
                    store::parse_date("2026-02-20").unwrap(),
                    150.0,
                    Right::Put,
                ),
                1,
                1.0,
                0.0,
            ),
        )
        .unwrap();
        let failure = undo_import_batch_for(&conn, &batch_id).unwrap_err();
        assert!(failure.contains("无法整批撤销"));
        assert_eq!(store::list_events(&conn, "main").unwrap().len(), 2);
        let batches = list_import_batches_for(&conn, "main").unwrap();
        assert_eq!(batches[0].remaining, 1);
        assert!(batches[0].undone_at.is_none());
    }

    #[test]
    fn import_commit_sorts_dates_before_allocating_sequences() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-05,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n\
                 2026-01-02,Sell to Open,MSFT,1,3.00,0,2026-02-20,400,P\n",
            ),
        )
        .unwrap();
        commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        let events = store::list_events(&conn, "main").unwrap();
        assert_eq!(events[0].symbol, "MSFT");
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[1].symbol, "AAPL");
        assert_eq!(events[1].seq, 2);
    }

    #[test]
    fn import_commit_rolls_back_the_whole_batch_when_a_row_cannot_replay() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,Buy to Close,AAPL,1,1.00,0,2026-02-20,150,P\n\
                 2026-01-03,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n",
            ),
        )
        .unwrap();
        assert_eq!(preview.counts.error, 0);
        let result = commit_for(&conn, commit_request(commit_rows(&preview), false));
        assert!(result.is_err());
        assert!(store::list_events(&conn, "main").unwrap().is_empty());
        assert_eq!(store::next_seq(&conn, "main").unwrap(), 1);
    }

    #[test]
    fn import_commit_blocks_duplicates_unless_explicitly_allowed() {
        let conn = db();
        let preview = preview_for(
            &conn,
            import_request(
                "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
                 2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n",
            ),
        )
        .unwrap();
        commit_for(&conn, commit_request(commit_rows(&preview), false)).unwrap();
        let repeat = commit_for(&conn, commit_request(commit_rows(&preview), false));
        assert!(repeat.unwrap_err().contains("重复"));
        assert_eq!(store::list_events(&conn, "main").unwrap().len(), 1);

        let allowed = commit_for(&conn, commit_request(commit_rows(&preview), true)).unwrap();
        assert_eq!(allowed.imported, 1);
        assert_eq!(allowed.duplicate_count, 1);
        assert_eq!(store::list_events(&conn, "main").unwrap().len(), 2);
    }

    #[test]
    fn import_save_mapping_rejects_bad_signature_and_empty_required_fields() {
        let conn = db();
        let mut mapping = crate::import::ColumnMapping::default();
        mapping.fields.insert(crate::import::Field::Date, 0);
        assert!(save_mapping_for(&conn, "nope", mapping.clone()).is_err());
        assert!(save_mapping_for(&conn, "0123456789abcdef", mapping.clone()).is_err());
        mapping.fields.insert(crate::import::Field::Symbol, 1);
        mapping.fields.insert(crate::import::Field::Action, 2);
        assert!(save_mapping_for(&conn, "0123456789abcdef", mapping).unwrap());
        assert!(
            store::get_setting_value(&conn, &crate::import::mapping_key("0123456789abcdef"))
                .unwrap()
                .is_some()
        );
    }

    fn vision_settings(api_key: Option<&str>, enabled: bool, consent: bool) -> VisionSettingsReq {
        VisionSettingsReq {
            base_url: "https://api.openai.com/v1/".into(),
            model: "gpt-4o".into(),
            api_key: api_key.map(str::to_string),
            enabled,
            consent,
        }
    }

    #[test]
    fn vision_settings_mask_the_key_and_require_consent_to_enable() {
        let conn = db();
        let saved =
            set_vision_for(&conn, vision_settings(Some("sk-test-1234"), false, false)).unwrap();
        assert_eq!(saved.base_url, "https://api.openai.com/v1");
        assert!(saved.has_key);
        assert_eq!(saved.key_hint, "1234");
        assert!(!saved.enabled);

        let error = set_vision_for(&conn, vision_settings(None, true, false)).unwrap_err();
        assert!(error.contains("隐私说明"), "{error}");
        assert!(vision_config(&conn).is_err());

        let enabled = set_vision_for(&conn, vision_settings(None, true, true)).unwrap();
        assert!(enabled.enabled && enabled.consent);
        let config = vision_config(&conn).unwrap();
        assert_eq!(config.api_key, "sk-test-1234");
        assert_eq!(config.model, "gpt-4o");

        let cleared = set_vision_for(&conn, vision_settings(Some(""), false, true)).unwrap();
        assert!(!cleared.has_key);
        assert!(cleared.key_hint.is_empty());
        assert!(vision_config(&conn).is_err());
    }

    #[test]
    fn vision_settings_reject_invalid_values_and_enable_without_a_key() {
        let conn = db();
        for req in [
            VisionSettingsReq {
                base_url: "http://api.openai.com/v1".into(),
                ..vision_settings(None, false, false)
            },
            VisionSettingsReq {
                model: " ".into(),
                ..vision_settings(None, false, false)
            },
            VisionSettingsReq {
                api_key: Some("short".into()),
                ..vision_settings(None, false, false)
            },
        ] {
            assert!(set_vision_for(&conn, req).is_err());
        }
        let error = set_vision_for(&conn, vision_settings(None, true, true)).unwrap_err();
        assert!(error.contains("API Key"), "{error}");
    }

    #[test]
    fn vision_extraction_reuses_the_preview_pipeline() {
        let conn = db();
        let extraction = crate::vision::to_extraction(
            vec![serde_json::json!({
                "date": "2026-01-02",
                "kind": "option_open_short",
                "symbol": "AAPL",
                "qty": 1,
                "price": 2.0,
                "fees": 1.0,
                "expiry": "2026-02-20",
                "strike": 150,
                "right": "P"
            })],
            Vec::new(),
            "gpt-4o",
        )
        .unwrap();
        let preview = extraction_preview_for(&conn, extraction, None, "vision").unwrap();
        assert_eq!(preview.mapping_source, "vision");
        assert_eq!(preview.rows.len(), 1);
        assert!(preview.warnings[0].contains("云端视觉（gpt-4o）"));
        assert_eq!(
            preview.rows[0].event.as_ref().unwrap().note.as_deref(),
            Some("云端视觉 · gpt-4o")
        );
    }

    #[test]
    fn dashboard_uses_the_contract_multiplier_for_collateral() {
        let conn = db();
        let expiry = store::parse_date("2026-02-20").unwrap();
        let mut contract = OptionContract::new("AAPL", expiry, 100.0, Right::Put);
        contract.multiplier = 50;
        store::insert_event(
            &conn,
            &Event::sell_option("main", "e1", 1, date(), contract, 2, 1.0, 0.0),
        )
        .unwrap();
        let dashboard = dashboard_for(&conn, "main").unwrap();
        assert_eq!(dashboard.summary.collateral, 10_000.0);
        assert_eq!(dashboard.summary.open_contracts, 2);
        assert_eq!(dashboard.summary.premium_open, 100.0);
    }

    #[test]
    fn build_event_clears_symbol_for_cash_and_requires_positive_amount() {
        let req: NewEventReq = serde_json::from_value(serde_json::json!({
            "date": "2026-01-02", "kind": "cash_deposit", "symbol": "aapl",
            "amount": 12_000.5
        }))
        .unwrap();
        let event = build_event(&req, "main", "e1", 1).unwrap();
        assert_eq!(event.kind, EventKind::CashDeposit);
        assert_eq!(event.symbol, "");
        assert_eq!(event.amount, 12_000.5);
        assert!(event.contract.is_none());
        assert_eq!(event.qty, 0);

        let withdrawal: NewEventReq = serde_json::from_value(serde_json::json!({
            "date": "2026-01-03", "kind": "cash_withdrawal", "symbol": "", "amount": 500.0
        }))
        .unwrap();
        let event = build_event(&withdrawal, "main", "e2", 2).unwrap();
        assert_eq!(event.kind, EventKind::CashWithdrawal);
        assert_eq!(event.symbol, "");

        for amount in [0.0, -1.0] {
            let bad: NewEventReq = serde_json::from_value(serde_json::json!({
                "date": "2026-01-02", "kind": "cash_deposit", "symbol": "", "amount": amount
            }))
            .unwrap();
            assert!(build_event(&bad, "main", "e3", 3).is_err());
        }
        let mut missing_symbol: NewEventReq = request();
        missing_symbol.symbol = "  ".into();
        assert!(build_event(&missing_symbol, "main", "e4", 4).is_err());
    }

    #[test]
    fn dashboard_reports_cash_coverage_and_shortfall_only_when_tracked() {
        let conn = db();
        let expiry = store::parse_date("2026-02-20").unwrap();
        store::insert_events(
            &conn,
            &[
                Event::cash_deposit("main", "main-dep", 1, date(), 20_000.0),
                Event::buy_shares("main", "main-buy", 2, date(), "AAPL", 100, 150.0, 0.0),
                Event::sell_option(
                    "main",
                    "put",
                    3,
                    date(),
                    OptionContract::new("AAPL", expiry, 150.0, Right::Put),
                    1,
                    2.0,
                    0.0,
                ),
            ],
        )
        .unwrap();
        let dashboard = dashboard_for(&conn, "main").unwrap();
        assert!(dashboard.summary.cash_tracked);
        assert_eq!(dashboard.summary.account_cash, 5_200.0);
        assert_eq!(dashboard.summary.cash_deposits, 20_000.0);
        assert_eq!(dashboard.summary.collateral, 15_000.0);
        let coverage = dashboard.summary.cash_coverage.unwrap();
        assert!((coverage - 5_200.0 / 15_000.0).abs() < 1e-9);
        assert_eq!(dashboard.summary.cash_shortfall, 9_800.0);

        let untracked = db();
        store::insert_event(
            &untracked,
            &Event::sell_option(
                "main",
                "put",
                1,
                date(),
                OptionContract::new("AAPL", expiry, 150.0, Right::Put),
                1,
                2.0,
                0.0,
            ),
        )
        .unwrap();
        let dashboard = dashboard_for(&untracked, "main").unwrap();
        assert!(!dashboard.summary.cash_tracked);
        assert!(dashboard.summary.cash_coverage.is_none());
        assert_eq!(dashboard.summary.cash_shortfall, 0.0);
        assert_eq!(dashboard.summary.account_cash, 200.0);
    }

    #[test]
    fn overview_sums_active_accounts_and_separates_untracked_cash() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_account(&conn, "second", "长期账户", "2026-11-04").unwrap();
        store::insert_account(&conn, "third", "未记录现金", "2026-11-04").unwrap();
        store::insert_account(&conn, "archived", "已归档", "2026-11-04").unwrap();
        let expiry = store::parse_date("2026-02-20").unwrap();
        let put = |account: &str, id: &str, seq: u64, symbol: &str, strike: f64, price: f64| {
            Event::sell_option(
                account,
                id,
                seq,
                date(),
                OptionContract::new(symbol, expiry, strike, Right::Put),
                1,
                price,
                0.0,
            )
        };
        store::insert_events(
            &conn,
            &[
                Event::cash_deposit("main", "main-dep", 1, date(), 20_000.0),
                Event::buy_shares("main", "main-buy", 2, date(), "AAPL", 100, 150.0, 0.0),
                put("main", "main-put", 3, "AAPL", 150.0, 2.0),
                Event::cash_deposit("second", "second-dep", 1, date(), 5_000.0),
                put("second", "second-put", 2, "MSFT", 100.0, 1.5),
                put("third", "third-put", 1, "NVDA", 200.0, 1.0),
                Event::cash_deposit("archived", "archived-dep", 1, date(), 50_000.0),
                put("archived", "archived-put", 2, "TSLA", 300.0, 2.0),
            ],
        )
        .unwrap();
        store::set_account_archived(&conn, "archived", true).unwrap();

        let overview = overview_for(&conn).unwrap();
        assert_eq!(overview.accounts.len(), 3);
        assert!(overview
            .accounts
            .iter()
            .all(|account| account.id != "archived"));
        let main = overview
            .accounts
            .iter()
            .find(|account| account.id == "main")
            .unwrap();
        assert_eq!(main.account_cash, 5_200.0);
        assert_eq!(main.collateral, 15_000.0);
        assert_eq!(main.cash_shortfall, 9_800.0);
        let third = overview
            .accounts
            .iter()
            .find(|account| account.id == "third")
            .unwrap();
        assert!(!third.cash_tracked);
        assert_eq!(third.account_cash, 100.0);

        let totals = overview.totals;
        assert_eq!(totals.account_count, 3);
        assert_eq!(totals.cash_tracked_accounts, 2);
        assert_eq!(totals.untracked_accounts, 1);
        assert_eq!(totals.untracked_put_accounts, 1);
        assert_eq!(totals.account_cash, 10_350.0);
        assert_eq!(totals.cash_deposits, 25_000.0);
        assert_eq!(totals.cash_withdrawals, 0.0);
        assert_eq!(totals.premium_open, 450.0);
        assert_eq!(totals.premium_realized, 0.0);
        assert_eq!(totals.collateral, 45_000.0);
        assert_eq!(totals.tracked_collateral, 25_000.0);
        assert_eq!(totals.shares_held, 100);
        assert_eq!(totals.open_contracts, 3);
        assert_eq!(totals.active_campaigns, 3);
        let coverage = totals.cash_coverage.unwrap();
        assert!((coverage - 10_350.0 / 25_000.0).abs() < 1e-9);
        assert_eq!(totals.cash_shortfall, 14_650.0);
    }

    #[test]
    fn overview_without_any_tracked_cash_reports_no_coverage() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let expiry = store::parse_date("2026-02-20").unwrap();
        store::insert_event(
            &conn,
            &Event::sell_option(
                "main",
                "put",
                1,
                date(),
                OptionContract::new("AAPL", expiry, 150.0, Right::Put),
                1,
                2.0,
                0.0,
            ),
        )
        .unwrap();

        let overview = overview_for(&conn).unwrap();
        assert_eq!(overview.accounts.len(), 1);
        assert_eq!(overview.accounts[0].account_cash, 200.0);
        assert!(!overview.accounts[0].cash_tracked);
        assert!(overview.totals.account_cash == 0.0);
        assert_eq!(overview.totals.collateral, 15_000.0);
        assert_eq!(overview.totals.untracked_put_accounts, 1);
        assert!(overview.totals.cash_coverage.is_none());
        assert_eq!(overview.totals.cash_shortfall, 0.0);
    }

    #[test]
    fn holdings_overview_aggregates_shares_and_pnl_across_accounts() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_account(&conn, "second", "长期账户", "2026-11-04").unwrap();
        store::insert_account(&conn, "archived", "已归档", "2026-11-04").unwrap();
        let expiry = store::parse_date("2026-02-20").unwrap();
        let expired_put = OptionContract::new("AAPL", expiry, 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::buy_shares("main", "main-buy", 1, date(), "AAPL", 100, 150.0, 0.0),
                Event::sell_option(
                    "main",
                    "main-put",
                    2,
                    date(),
                    expired_put.clone(),
                    1,
                    2.0,
                    0.0,
                ),
                Event::expire_option("main", "main-expire", 3, expiry, expired_put, 1),
                Event::buy_shares("second", "second-buy", 1, date(), "MSFT", 50, 100.0, 0.0),
                Event::sell_option(
                    "second",
                    "second-put",
                    2,
                    date(),
                    OptionContract::new("NVDA", expiry, 200.0, Right::Put),
                    1,
                    1.0,
                    0.0,
                ),
                Event::buy_shares(
                    "archived",
                    "archived-buy",
                    1,
                    date(),
                    "TSLA",
                    10,
                    300.0,
                    0.0,
                ),
            ],
        )
        .unwrap();
        store::set_account_archived(&conn, "archived", true).unwrap();
        store::upsert_price(&conn, "AAPL", date(), 160.0).unwrap();

        let view = holdings_for(&conn).unwrap();
        assert_eq!(view.holdings.len(), 2);
        assert!(view
            .holdings
            .iter()
            .all(|holding| holding.account_id != "archived"));

        let main = view
            .holdings
            .iter()
            .find(|holding| holding.account_id == "main")
            .unwrap();
        assert_eq!(main.shares, 100);
        assert_eq!(main.cost_a, Some(150.0));
        assert_eq!(main.cost_b, Some(148.0));
        assert_eq!(main.price, Some(160.0));
        assert_eq!(main.market_value, Some(16_000.0));
        assert_eq!(main.cost_basis, Some(14_800.0));
        assert_eq!(main.unrealized_pnl, Some(1_200.0));
        let pct = main.unrealized_pct.unwrap();
        assert!((pct - 1_200.0 / 14_800.0).abs() < 1e-9);

        let second = view
            .holdings
            .iter()
            .find(|holding| holding.account_id == "second")
            .unwrap();
        assert_eq!(second.shares, 50);
        assert_eq!(second.cost_a, Some(100.0));
        assert_eq!(second.price, None);
        assert_eq!(second.unrealized_pnl, None);

        assert_eq!(view.options.len(), 1);
        assert_eq!(view.options[0].contract, "NVDA 2026-02-20 200P");
        assert_eq!(view.options[0].collateral, 20_000.0);

        let totals = view.totals;
        assert_eq!(totals.account_count, 2);
        assert_eq!(totals.holding_count, 2);
        assert_eq!(totals.priced_holdings, 1);
        assert_eq!(totals.unpriced_holdings, 1);
        assert_eq!(totals.total_shares, 150);
        assert_eq!(totals.market_value, 16_000.0);
        assert_eq!(totals.cost_basis, 14_800.0);
        assert_eq!(totals.unrealized_pnl, 1_200.0);
        assert_eq!(totals.premium_realized, 200.0);
        assert_eq!(totals.premium_open, 100.0);
        assert_eq!(totals.option_count, 1);
        assert_eq!(totals.open_contracts, 1);
        assert_eq!(totals.option_collateral, 20_000.0);
    }

    #[test]
    fn open_options_are_valued_against_the_stored_chain() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let expiry = store::today() + time::Duration::days(30);
        let contract = OptionContract::new("AAPL", expiry, 100.0, Right::Put);
        store::insert_events(
            &conn,
            &[Event::sell_option(
                "main",
                "put",
                1,
                date(),
                contract.clone(),
                1,
                2.0,
                0.0,
            )],
        )
        .unwrap();
        chain_fixture(&conn, "AAPL", expiry, 100.0, Right::Put, Some(0.5));

        let view = holdings_for(&conn).unwrap();
        assert_eq!(view.options.len(), 1);
        let option = &view.options[0];
        assert_eq!(option.mark, Some(0.5));
        assert_eq!(option.chain_status, "stale");
        assert_eq!(
            option.chain_fetched_at.as_deref(),
            Some("2020-01-01 00:00:00")
        );
        assert_eq!(option.close_cost, Some(50.0));
        assert_eq!(option.unrealized_pnl, Some(150.0));
        assert_eq!(option.collateral, 10_000.0);
        assert!((option.unrealized_pct.unwrap() - 0.75).abs() < 1e-9);
        assert!((option.collateral_return_pct.unwrap() - 0.015).abs() < 1e-9);

        let totals = view.totals;
        assert_eq!(totals.option_priced_count, 1);
        assert_eq!(totals.option_unpriced_count, 0);
        assert_eq!(totals.option_close_cost, 50.0);
        assert_eq!(totals.option_unrealized_pnl, 150.0);
        assert!((totals.option_unrealized_pct.unwrap() - 0.75).abs() < 1e-9);

        let positions = positions_for(&conn, "main").unwrap();
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].unrealized_pnl, Some(150.0));
        assert_eq!(positions[0].chain_status, "stale");
    }

    #[test]
    fn unpriced_options_stay_out_of_the_totals() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let expiry = store::today() + time::Duration::days(30);
        store::insert_events(
            &conn,
            &[
                Event::sell_option(
                    "main",
                    "aapl",
                    1,
                    date(),
                    OptionContract::new("AAPL", expiry, 100.0, Right::Put),
                    1,
                    2.0,
                    0.0,
                ),
                Event::sell_option(
                    "main",
                    "msft",
                    2,
                    date(),
                    OptionContract::new("MSFT", expiry, 200.0, Right::Call),
                    1,
                    3.0,
                    0.0,
                ),
            ],
        )
        .unwrap();
        chain_fixture(&conn, "AAPL", expiry, 100.0, Right::Put, Some(0.5));

        let view = holdings_for(&conn).unwrap();
        let unpriced = view
            .options
            .iter()
            .find(|option| option.symbol == "MSFT")
            .unwrap();
        assert!(unpriced.unrealized_pnl.is_none());
        assert_eq!(unpriced.chain_status, "missing");
        assert_eq!(view.totals.option_priced_count, 1);
        assert_eq!(view.totals.option_unpriced_count, 1);
        assert_eq!(view.totals.option_unrealized_pnl, 150.0);
    }

    #[test]
    fn contract_beyond_the_stored_chain_is_labelled_out_of_range() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let near = store::today() + time::Duration::days(30);
        let leaps = store::today() + time::Duration::days(775);
        store::insert_events(
            &conn,
            &[Event::sell_option(
                "main",
                "soxl",
                1,
                date(),
                OptionContract::new("SOXL", leaps, 100.0, Right::Call),
                1,
                17.0,
                0.0,
            )],
        )
        .unwrap();
        chain_fixture(&conn, "SOXL", near, 100.0, Right::Call, Some(1.0));

        let view = holdings_for(&conn).unwrap();
        let option = &view.options[0];
        assert_eq!(option.chain_status, "out_of_range");
        assert!(option.unrealized_pnl.is_none());
        assert_eq!(view.totals.option_unpriced_count, 1);
    }

    #[test]
    fn cash_movements_are_newest_first_with_running_balance_and_limit() {
        let conn = db();
        let at = |value: &str| store::parse_date(value).unwrap();
        let expiry = at("2026-02-20");
        store::insert_events(
            &conn,
            &[
                Event::cash_deposit("main", "dep", 1, at("2026-01-02"), 10_000.0),
                Event::buy_shares("main", "buy", 2, at("2026-01-05"), "AAPL", 10, 100.0, 0.0),
                Event::sell_option(
                    "main",
                    "put",
                    3,
                    at("2026-01-06"),
                    OptionContract::new("AAPL", expiry, 100.0, Right::Put),
                    1,
                    1.5,
                    0.0,
                ),
                Event::cash_withdrawal("main", "wd", 4, at("2026-01-10"), 250.0),
                Event::expire_option(
                    "main",
                    "exp",
                    5,
                    at("2026-02-20"),
                    OptionContract::new("AAPL", expiry, 100.0, Right::Put),
                    1,
                ),
            ],
        )
        .unwrap();
        let all = cash_movements_for(&conn, "main", 60).unwrap();
        assert_eq!(all.len(), 4, "expiry has no cash effect");
        assert_eq!(all[0].kind, "cash_withdrawal");
        assert_eq!(all[0].balance_after, 8_900.0);
        assert_eq!(all[1].kind, "option_open_short");
        assert_eq!(all[1].amount, 150.0);
        assert_eq!(all[1].balance_after, 9_150.0);
        assert_eq!(all[2].kind, "shares_buy");
        assert_eq!(all[2].amount, -1_000.0);
        assert_eq!(all[2].balance_after, 9_000.0);
        assert_eq!(all[3].kind, "cash_deposit");
        assert_eq!(all[3].balance_after, 10_000.0);

        let limited = cash_movements_for(&conn, "main", 2).unwrap();
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].kind, "cash_withdrawal");
        assert_eq!(limited[1].kind, "option_open_short");
    }

    #[test]
    fn build_event_accepts_splits_and_requires_both_terms() {
        let req: NewEventReq = serde_json::from_value(serde_json::json!({
            "date": "2026-03-01", "kind": "stock_split", "symbol": " aapl ",
            "qty": 0, "price": 0, "fees": 0, "amount": 0,
            "splitNumerator": 2, "splitDenominator": 1, "splitCashInLieu": null
        }))
        .unwrap();
        let event = build_event(&req, "main", "e1", 1).unwrap();
        assert_eq!(event.kind, EventKind::Split);
        assert_eq!(event.symbol, "AAPL");
        assert!(event.contract.is_none());
        assert_eq!(event.qty, 0);
        assert_eq!(
            event.split,
            Some(wheel_core::SplitTerms {
                numerator: 2,
                denominator: 1,
                cash_in_lieu: None,
            })
        );

        let missing_denominator: NewEventReq = serde_json::from_value(serde_json::json!({
            "date": "2026-03-01", "kind": "stock_split", "symbol": "AAPL",
            "qty": 0, "price": 0, "fees": 0, "amount": 0, "splitNumerator": 2
        }))
        .unwrap();
        assert!(build_event(&missing_denominator, "main", "e2", 2).is_err());

        let with_cash: NewEventReq = serde_json::from_value(serde_json::json!({
            "date": "2026-03-01", "kind": "stock_split", "symbol": "AAPL",
            "qty": 0, "price": 0, "fees": 0, "amount": 0,
            "splitNumerator": 1, "splitDenominator": 10, "splitCashInLieu": 3.25
        }))
        .unwrap();
        let event = build_event(&with_cash, "main", "e3", 3).unwrap();
        assert_eq!(event.split.unwrap().cash_in_lieu, Some(3.25));
    }

    #[test]
    fn watchlist_normalizes_and_scans_against_recorded_cash() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let saved = save_watchlist(
            &conn,
            vec![" aapl ".into(), "AAPL".into(), "msft".into(), "  ".into()],
        )
        .unwrap();
        assert_eq!(saved.symbols, vec!["AAPL", "MSFT"]);
        assert_eq!(load_watchlist(&conn).unwrap().symbols, saved.symbols);

        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_event(
            &conn,
            &Event::cash_deposit("main", "dep", 1, date(), 20_000.0),
        )
        .unwrap();
        store::upsert_price(&conn, "AAPL", date(), 100.0).unwrap();
        chain_fixture(
            &conn,
            "AAPL",
            store::today() + time::Duration::days(30),
            90.0,
            Right::Put,
            Some(1.0),
        );
        save_watchlist(&conn, vec!["AAPL".into()]).unwrap();

        let view = scan_watchlist_for(
            &conn,
            "main",
            wheel_scan::ScanSettings {
                delta_min: 0.0,
                delta_max: 1.0,
                liquidity_filter: false,
                price_source: wheel_scan::PriceSource::Mark,
                ..wheel_scan::ScanSettings::default()
            },
        )
        .unwrap();
        assert_eq!(view.account_name, "默认账户");
        assert_eq!(view.cash, Some(20_000.0));
        let outcome = view.symbols[0].outcome.as_ref().unwrap();
        assert_eq!(outcome.candidates.len(), 1);
        assert_eq!(outcome.candidates[0].qty, 2);
        assert_eq!(outcome.candidates[0].cash_required, 18_000.0);
    }

    #[test]
    fn all_accounts_reports_list_each_account_and_merge_totals() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_account(&conn, "second", "长期账户", "2026-01-01").unwrap();
        let at = |value: &str| store::parse_date(value).unwrap();
        let contract = OptionContract::new("AAPL", at("2026-02-20"), 150.0, Right::Put);
        store::insert_events(
            &conn,
            &[
                Event::sell_option(
                    "main",
                    "sto",
                    1,
                    at("2026-01-05"),
                    contract.clone(),
                    1,
                    2.0,
                    1.0,
                ),
                Event::close_option("main", "btc", 2, at("2026-02-20"), contract, 1, 0.5, 1.0),
                Event::buy_shares("second", "buy", 1, at("2026-03-01"), "MSFT", 10, 300.0, 0.0),
                Event::dividend("second", "div", 2, at("2026-03-10"), "MSFT", 2.0, 10),
            ],
        )
        .unwrap();

        let view = all_accounts_reports_for(&conn).unwrap();
        assert_eq!(view.accounts.len(), 2);
        let premium: f64 = view
            .accounts
            .iter()
            .map(|account| account.monthly.total.premium)
            .sum();
        assert!((view.monthly.total.premium - premium).abs() < 1e-9);
        assert_eq!(view.monthly.total.dividends, 20.0);
        assert_eq!(
            view.monthly
                .months
                .iter()
                .map(|month| month.month.as_str())
                .collect::<Vec<_>>(),
            vec!["2026-02", "2026-03"]
        );
        assert_eq!(view.annual.available_years, vec![2026]);
        let year = &view.annual.years[0];
        assert_eq!(year.months.len(), 2);
        assert_eq!(year.symbols.len(), 2);
        let account_total: f64 = view
            .accounts
            .iter()
            .map(|account| {
                account
                    .annual
                    .years
                    .iter()
                    .map(|year| year.total.total)
                    .sum::<f64>()
            })
            .sum();
        let merged_total: f64 = view.annual.years.iter().map(|year| year.total.total).sum();
        assert!((merged_total - account_total).abs() < 1e-9);

        store::set_account_archived(&conn, "second", true).unwrap();
        let view = all_accounts_reports_for(&conn).unwrap();
        assert_eq!(view.accounts.len(), 1);
        assert_eq!(view.monthly.total.dividends, 0.0);
    }

    #[test]
    fn audit_log_filters_by_account_action_and_limit() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_event(
            &conn,
            &Event::buy_shares("main", "buy", 1, date(), "AAPL", 10, 150.0, 0.0),
        )
        .unwrap();
        let corrected = Event::buy_shares("main", "buy", 1, date(), "AAPL", 10, 149.0, 0.0);
        store::update_event(&conn, &corrected).unwrap();
        store::delete_event(&conn, "buy").unwrap();

        let all = audit_log_for(&conn, None, None, None).unwrap();
        assert_eq!(all.entries.len(), 3);
        assert_eq!(all.entries[0].action, "delete");
        assert_eq!(all.entries[0].account_name, "默认账户");

        let updates =
            audit_log_for(&conn, Some("main".into()), Some("update".into()), Some(1)).unwrap();
        assert_eq!(updates.entries.len(), 1);
        assert_eq!(updates.entries[0].before.as_ref().unwrap().price, 150.0);
        assert_eq!(updates.entries[0].after.as_ref().unwrap().price, 149.0);
        assert!(audit_log_for(&conn, None, Some("bogus".into()), None).is_err());
    }

    #[test]
    fn campaign_notes_attach_to_a_live_campaign_and_clear_when_empty() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        store::insert_event(
            &conn,
            &Event::buy_shares("main", "buy", 1, date(), "AAPL", 10, 150.0, 0.0),
        )
        .unwrap();

        let saved = set_campaign_note_for(&conn, "main", "main#c0", "  第一轮：等财报后卖 Put  ")
            .unwrap()
            .unwrap();
        assert_eq!(saved.campaign_id, "main#c0");
        assert_eq!(saved.note, "第一轮：等财报后卖 Put");
        let notes = campaign_notes_for(&conn, "main").unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].note, "第一轮：等财报后卖 Put");

        assert!(set_campaign_note_for(&conn, "main", "main#c9", "不存在的战役").is_err());
        assert!(set_campaign_note_for(&conn, "main", "main#c0", &"字".repeat(4001)).is_err());

        assert!(set_campaign_note_for(&conn, "main", "main#c0", "   ")
            .unwrap()
            .is_none());
        assert!(campaign_notes_for(&conn, "main").unwrap().is_empty());
    }

    #[test]
    fn onboarding_starts_empty_and_demo_account_seeds_a_readable_ledger() {
        let conn = db();
        store::ensure_account(&conn, "main", "默认账户").unwrap();
        let status = onboarding_status_for(&conn).unwrap();
        assert!(status.needed);
        assert!(!status.has_events);
        assert_eq!(status.account_count, 1);
        assert!(status.demo_account_id.is_none());

        let demo = create_demo_account_for(&conn).unwrap();
        assert!(demo.starts_with(DEMO_ACCOUNT_PREFIX));
        let status = onboarding_status_for(&conn).unwrap();
        assert!(!status.needed);
        assert!(status.has_events);
        assert_eq!(status.demo_account_id.as_deref(), Some(demo.as_str()));
        assert_eq!(create_demo_account_for(&conn).unwrap(), demo);

        let derived = derive(&conn, &demo).unwrap();
        assert!(!derived.positions.is_empty());
        let reports = all_accounts_reports_for(&conn).unwrap();
        assert!(reports.monthly.total.premium > 0.0);
        assert!(reports.monthly.total.dividends > 0.0);
    }
}
