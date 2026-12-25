//! CSV import: parsing, column mapping, normalization and deduplication.
//!
//! Everything here is pure: no database, no Tauri state and no filesystem
//! access. The command layer feeds existing events in and takes candidate rows
//! out, so the whole adapter is testable without an app handle.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use time::format_description::FormatItem;
use time::macros::format_description;
use time::{Date, Month};
use wheel_core::Event;

pub const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ROWS: usize = 5_000;
pub const MAX_COLUMNS: usize = 64;
const MAX_CELL_CHARS: usize = 4_096;
const MAPPING_KEY_PREFIX: &str = "importMapping:v1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    Date,
    Kind,
    Action,
    Symbol,
    OptionSymbol,
    Qty,
    Price,
    Fees,
    Amount,
    Expiry,
    Strike,
    Right,
    Multiplier,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delimiter {
    Comma,
    Semicolon,
    Tab,
}

impl Delimiter {
    pub fn as_char(self) -> char {
        match self {
            Delimiter::Comma => ',',
            Delimiter::Semicolon => ';',
            Delimiter::Tab => '\t',
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Delimiter::Comma => ",",
            Delimiter::Semicolon => ";",
            Delimiter::Tab => "\t",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DateFormat {
    #[default]
    Auto,
    YearMonthDay,
    MonthDayYear,
    Chinese,
}

/// Broker-specific row parsing selected by the import dropdown. Only the
/// Schwab preset opts into Schwab's extras; every other preset, including
/// Firstrade, keeps the generic normalization path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BrokerFormat {
    #[default]
    Generic,
    Schwab,
}

impl BrokerFormat {
    pub fn from_preset(preset: Option<&str>) -> Self {
        match preset.map(str::trim) {
            Some("schwab") => BrokerFormat::Schwab,
            _ => BrokerFormat::Generic,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMapping {
    #[serde(default)]
    pub fields: BTreeMap<Field, usize>,
    #[serde(default)]
    pub date_format: DateFormat,
    #[serde(default)]
    pub delimiter: Option<Delimiter>,
    /// `None` means "trust the file"; an explicit value overrides detection.
    #[serde(default)]
    pub has_header: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateEvent {
    pub date: String,
    pub kind: String,
    pub symbol: String,
    #[serde(default)]
    pub qty: u32,
    #[serde(default)]
    pub price: f64,
    #[serde(default)]
    pub fees: f64,
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub expiry: Option<String>,
    #[serde(default)]
    pub strike: Option<f64>,
    #[serde(default)]
    pub right: Option<String>,
    #[serde(default = "default_multiplier")]
    pub multiplier: u32,
    #[serde(default)]
    pub note: Option<String>,
}

fn default_multiplier() -> u32 {
    100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RowStatus {
    Ok,
    Warning,
    Duplicate,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateRow {
    /// 1-based logical data row (quoted newlines do not advance it).
    pub row_number: u32,
    /// 1-based physical line where the record starts, for diagnostics.
    pub line: u32,
    pub status: RowStatus,
    pub messages: Vec<String>,
    pub cells: Vec<String>,
    pub raw: String,
    pub event: Option<CandidateEvent>,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCounts {
    pub total: usize,
    pub ok: usize,
    pub warning: usize,
    pub duplicate: usize,
    pub error: usize,
    pub selected: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub headers: Vec<String>,
    pub signature: String,
    pub delimiter: String,
    pub header_line: u32,
    pub mapping: ColumnMapping,
    pub mapping_source: String,
    pub rows: Vec<CandidateRow>,
    pub counts: ImportCounts,
    pub warnings: Vec<String>,
    /// Existing ledger rows inside this statement's symbols and date range
    /// that "replace old records" mode would remove.
    pub replacement: Option<ReplacementPreview>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementEvent {
    pub id: String,
    pub date: String,
    pub kind: String,
    pub symbol: String,
    pub expiry: Option<String>,
    pub strike: Option<f64>,
    pub right: Option<String>,
    pub qty: u32,
    pub price: f64,
    pub fees: f64,
    pub amount: f64,
    pub note: Option<String>,
}

/// What "以账单为准，替换旧记录" would replace if the statement were committed.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementPreview {
    pub symbols: Vec<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub events: Vec<ReplacementEvent>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub imported: usize,
    pub event_ids: Vec<String>,
    pub account_id: String,
    pub note_prefix: String,
    pub duplicate_count: usize,
    /// Old ledger rows removed by replace mode; undoing the batch restores them.
    pub replaced: usize,
    /// `None` when the batch metadata could not be persisted after the events
    /// were already committed; the import itself still succeeded.
    pub batch_id: Option<String>,
    pub batch_saved: bool,
}

/// A single import run, stored as JSON under a `settings` key so that a whole
/// batch can be undone later without changing the database schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBatch {
    pub id: String,
    pub account_id: String,
    pub origin: String,
    pub note_prefix: String,
    pub created_at: String,
    pub imported: usize,
    pub event_ids: Vec<String>,
    /// Old rows removed by replace mode; undo restores them.
    #[serde(default)]
    pub replaced_event_ids: Vec<String>,
    #[serde(default)]
    pub undone_at: Option<String>,
    #[serde(default)]
    pub undone_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBatchView {
    pub id: String,
    pub origin: String,
    pub created_at: String,
    pub imported: usize,
    /// Events from this batch that are still active in the ledger.
    pub remaining: usize,
    /// Old ledger rows this batch replaced; undo brings them back.
    pub replaced: usize,
    pub undone_at: Option<String>,
    pub undone_count: usize,
}

#[derive(Debug, Clone)]
pub struct CsvRecord {
    pub line: u32,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedDocument {
    pub headers: Vec<String>,
    pub records: Vec<CsvRecord>,
    pub delimiter: Delimiter,
    pub signature: String,
    pub header_line: u32,
    pub has_header: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OccOption {
    pub underlying: String,
    pub expiry: String,
    pub strike: f64,
    pub right: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionResult {
    Kind(&'static str),
    Unsupported(String),
    Unknown(String),
}

// ---------------------------------------------------------------------------
// CSV parsing
// ---------------------------------------------------------------------------

/// RFC 4180 parser: quoted cells may contain delimiters, doubled quotes and
/// newlines. BOM, LF, CRLF and bare CR are accepted.
pub fn parse_csv(text: &str, delimiter: char) -> Result<Vec<CsvRecord>, String> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut line = 1u32;
    let mut record_line = 1u32;
    let mut quoted = false;
    let mut chars = body.chars().peekable();

    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        cell.push('"');
                    } else {
                        quoted = false;
                    }
                }
                '\n' => {
                    line += 1;
                    cell.push('\n');
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    line += 1;
                    cell.push('\n');
                }
                other => cell.push(other),
            }
        } else if ch == '"' && cell.trim().is_empty() {
            cell.clear();
            quoted = true;
        } else if ch == delimiter {
            cells.push(std::mem::take(&mut cell));
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            cells.push(std::mem::take(&mut cell));
            push_record(&mut records, &mut cells, record_line)?;
            line += 1;
            record_line = line;
        } else {
            cell.push(ch);
        }
    }
    if quoted {
        return Err("CSV 引号未闭合".to_string());
    }
    if !cell.is_empty() || !cells.is_empty() {
        cells.push(cell);
        push_record(&mut records, &mut cells, record_line)?;
    }
    if records.is_empty() {
        return Err("CSV 没有可解析的内容".to_string());
    }
    Ok(records)
}

fn push_record(
    records: &mut Vec<CsvRecord>,
    cells: &mut Vec<String>,
    line: u32,
) -> Result<(), String> {
    if records.len() > MAX_ROWS {
        return Err(format!("CSV 行数超过上限 {MAX_ROWS}"));
    }
    if cells.len() > MAX_COLUMNS {
        return Err(format!("CSV 列数超过上限 {MAX_COLUMNS}"));
    }
    let trimmed: Vec<String> = cells
        .drain(..)
        .map(|cell| cell.chars().take(MAX_CELL_CHARS).collect())
        .collect();
    records.push(CsvRecord {
        line,
        cells: trimmed,
    });
    Ok(())
}

/// Count each candidate separator outside quotes on the first logical line.
pub fn detect_delimiter(text: &str) -> Delimiter {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut counts = [0usize; 3];
    let mut quoted = false;
    for ch in body.chars() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            '\n' | '\r' if !quoted => break,
            _ => {}
        }
    }
    if counts[1] > counts[0] && counts[1] >= counts[2] {
        Delimiter::Semicolon
    } else if counts[2] > counts[0] && counts[2] > counts[1] {
        Delimiter::Tab
    } else {
        Delimiter::Comma
    }
}

fn normalize_header(value: &str) -> String {
    let cleaned: String = value
        .trim_start_matches('\u{feff}')
        .chars()
        .map(|ch| if ch == '\u{a0}' { ' ' } else { ch })
        .collect();
    let mut out = String::new();
    for word in cleaned.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out.trim_end_matches(':').to_string()
}

pub fn header_signature(headers: &[String]) -> String {
    let joined = headers
        .iter()
        .map(|header| normalize_header(header))
        .collect::<Vec<_>>()
        .join("\u{1f}");
    format!("{:016x}", fnv1a(joined.as_bytes()))
}

pub fn mapping_key(signature: &str) -> String {
    format!("{MAPPING_KEY_PREFIX}{signature}")
}

pub fn is_valid_signature(signature: &str) -> bool {
    signature.len() == 16 && signature.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---------------------------------------------------------------------------
// Headers and mapping
// ---------------------------------------------------------------------------

const ALIASES: &[(Field, &[&str])] = &[
    (
        Field::Date,
        &[
            "date",
            "trade date",
            "transaction date",
            "settlement date",
            "日期",
            "成交日期",
            "交易日期",
            "发生日期",
        ],
    ),
    (
        Field::Kind,
        &[
            "kind",
            "event",
            "event type",
            "类型",
            "交易类型",
            "事件类型",
        ],
    ),
    (
        Field::Action,
        &[
            "action",
            "side",
            "direction",
            "instruction",
            "type",
            "方向",
            "买卖",
            "买/卖",
            "交易方向",
            "操作",
            "交易类别",
        ],
    ),
    (
        Field::Symbol,
        &[
            "symbol",
            "ticker",
            "underlying",
            "stock code",
            "代码",
            "标的",
            "标的代码",
            "证券代码",
            "股票代码",
            "代号",
        ],
    ),
    (
        Field::OptionSymbol,
        &[
            "option symbol",
            "contract",
            "contract symbol",
            "occ symbol",
            "合约代码",
            "期权代码",
            "合约",
        ],
    ),
    (
        Field::Qty,
        &[
            "qty",
            "quantity",
            "shares",
            "contracts",
            "数量",
            "成交数量",
            "股数",
            "张数",
            "手数",
        ],
    ),
    (
        Field::Price,
        &[
            "price",
            "trade price",
            "avg price",
            "average price",
            "成交价",
            "价格",
            "均价",
            "成交均价",
        ],
    ),
    (
        Field::Fees,
        &[
            "fees",
            "fee",
            "commission",
            "commission fee",
            "费用",
            "手续费",
            "佣金",
            "交易费用",
        ],
    ),
    (
        Field::Amount,
        &[
            "amount",
            "net amount",
            "gross amount",
            "proceeds",
            "金额",
            "成交金额",
            "净金额",
            "发生金额",
        ],
    ),
    (
        Field::Expiry,
        &[
            "expiry",
            "expiration",
            "expiration date",
            "到期日",
            "到期日期",
            "行权日",
        ],
    ),
    (
        Field::Strike,
        &["strike", "strike price", "行权价", "执行价", "行使价"],
    ),
    (
        Field::Multiplier,
        &[
            "multiplier",
            "contract size",
            "shares per contract",
            "乘数",
            "合约乘数",
            "每手股数",
        ],
    ),
    (
        Field::Right,
        &[
            "right",
            "put/call",
            "option type",
            "call/put",
            "期权类型",
            "看涨看跌",
            "认购认沽",
            "方向类型",
        ],
    ),
    (
        Field::Note,
        &[
            "note",
            "notes",
            "memo",
            "description",
            "备注",
            "说明",
            "摘要",
        ],
    ),
];

/// Broker export presets. Presets only add header aliases that are specific
/// to a broker's export; the generic alias table remains the fallback.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrokerPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
}

const PRESETS: &[BrokerPreset] = &[
    BrokerPreset {
        id: "ibkr",
        name: "盈透 IBKR",
        note: "识别 Transaction Type、Commission、Description 等 Activity Statement 表头。",
    },
    BrokerPreset {
        id: "futu",
        name: "富途",
        note: "识别 成交时间 / 证券代码 / 方向 / 成交数量 / 交易费用 等表头。",
    },
    BrokerPreset {
        id: "tiger",
        name: "老虎",
        note: "识别 成交时间 / 代码 / 交易方向 / 成交数量 / 佣金 等表头。",
    },
    BrokerPreset {
        id: "schwab",
        name: "嘉信 Schwab",
        note: "识别 Date / Action / Symbol（含 SOXL 12/24/2026 25.00 P 期权格式）/ Description / Fees & Comm / Amount，支持 as of 日期与 Assigned 行。",
    },
    BrokerPreset {
        id: "firstrade",
        name: "第一证券 Firstrade",
        note: "识别 日期 / 交易类别 / 代号 / 说明 等表头，并从 OCC 代号与说明中的 OPEN / CLOSING 推断期权开平仓。",
    },
];

pub fn presets() -> &'static [BrokerPreset] {
    PRESETS
}

fn preset_aliases(id: &str) -> Option<&'static [(Field, &'static [&'static str])]> {
    match id {
        "ibkr" => Some(&[
            (Field::Date, &["trade date", "settle date"]),
            (Field::Action, &["transaction type"]),
            (Field::Symbol, &["symbol"]),
            (Field::OptionSymbol, &["description"]),
            (Field::Qty, &["quantity"]),
            (Field::Price, &["price", "t. price"]),
            (Field::Fees, &["commission", "comm/fee"]),
            (Field::Amount, &["amount"]),
        ]),
        "futu" => Some(&[
            (Field::Date, &["成交时间", "成交日期"]),
            (Field::Action, &["方向", "买卖方向"]),
            (Field::Symbol, &["证券代码", "代码"]),
            (Field::Qty, &["成交数量"]),
            (Field::Price, &["成交价格", "成交价"]),
            (Field::Fees, &["交易费用", "费用"]),
            (Field::Amount, &["总金额", "成交金额"]),
            (Field::Note, &["名称"]),
        ]),
        "tiger" => Some(&[
            (Field::Date, &["成交时间", "成交日期"]),
            (Field::Action, &["交易方向", "方向"]),
            (Field::Symbol, &["代码", "证券代码"]),
            (Field::Qty, &["成交数量"]),
            (Field::Price, &["成交价格", "成交价"]),
            (Field::Fees, &["佣金", "费用"]),
            (Field::Amount, &["交易金额", "成交金额"]),
            (Field::Note, &["名称"]),
        ]),
        "schwab" => Some(&[
            (Field::Date, &["date"]),
            (Field::Action, &["action"]),
            (Field::Symbol, &["symbol"]),
            (Field::Note, &["description"]),
            (Field::Qty, &["quantity"]),
            (Field::Price, &["price"]),
            (Field::Fees, &["fees & comm", "fees & commissions"]),
            (Field::Amount, &["amount"]),
        ]),
        "firstrade" => Some(&[
            (Field::Date, &["date", "trade date", "日期"]),
            (Field::Action, &["action", "type", "交易类别"]),
            (Field::Symbol, &["symbol", "代号"]),
            (Field::OptionSymbol, &["description", "期权合约代码"]),
            (Field::Qty, &["quantity", "数量"]),
            (Field::Price, &["price", "价格"]),
            (Field::Fees, &["fees", "commission", "费用"]),
            (Field::Amount, &["amount", "金额"]),
            (Field::Note, &["description", "说明"]),
        ]),
        _ => None,
    }
}

fn alias_fields(header: &str, preset: Option<&[(Field, &[&str])]>) -> Vec<Field> {
    let normalized = normalize_header(header);
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut matched = Vec::new();
    if let Some(aliases) = preset {
        for (field, names) in aliases {
            if names
                .iter()
                .any(|alias| normalize_header(alias) == normalized)
                && !matched.contains(field)
            {
                matched.push(*field);
            }
        }
    }
    for (field, aliases) in ALIASES {
        if aliases
            .iter()
            .any(|alias| normalize_header(alias) == normalized)
            && !matched.contains(field)
        {
            matched.push(*field);
        }
    }
    matched
}

pub fn auto_map(headers: &[String]) -> (ColumnMapping, Vec<String>) {
    auto_map_with_preset(headers, None)
}

pub fn auto_map_with_preset(
    headers: &[String],
    preset: Option<&str>,
) -> (ColumnMapping, Vec<String>) {
    let preset_name = preset.and_then(|id| presets().iter().find(|item| item.id == id));
    let aliases = preset.and_then(preset_aliases);
    let mut mapping = ColumnMapping::default();
    let mut warnings = Vec::new();
    for (index, header) in headers.iter().enumerate() {
        let matched = alias_fields(header, aliases);
        if matched.is_empty() {
            continue;
        }
        if matched.len() > 1 {
            warnings.push(format!(
                "表头“{header}”可能对应多个字段，已按{}处理，可在映射中修改。",
                field_label(matched[0])
            ));
        }
        let target = matched
            .iter()
            .copied()
            .find(|field| !mapping.fields.contains_key(field));
        match target {
            Some(field) => {
                mapping.fields.insert(field, index);
            }
            None => warnings.push(format!("表头“{header}”没有可用的目标字段，已忽略。")),
        }
    }
    mapping.has_header = Some(true);
    if preset == Some("schwab") {
        mapping.date_format = DateFormat::MonthDayYear;
    }
    match preset {
        Some(id) if preset_name.is_none() => {
            warnings.push(format!("未知的券商预设“{id}”，已改用通用表头识别。"));
        }
        Some(_) => warnings.push(format!(
            "已应用{}预设，识别 {} 个字段；请确认列映射。",
            preset_name.map(|item| item.name).unwrap_or("券商"),
            mapping.fields.len()
        )),
        None => {}
    }
    (mapping, warnings)
}

pub fn field_label(field: Field) -> &'static str {
    match field {
        Field::Date => "交易日期",
        Field::Kind => "交易类型（规范值）",
        Field::Action => "方向 / 买卖",
        Field::Symbol => "标的代码",
        Field::OptionSymbol => "期权合约代码",
        Field::Qty => "数量",
        Field::Price => "价格",
        Field::Fees => "费用",
        Field::Amount => "金额",
        Field::Expiry => "到期日",
        Field::Strike => "行权价",
        Field::Right => "看涨 / 看跌",
        Field::Multiplier => "每手股数 / 乘数",
        Field::Note => "备注",
    }
}

pub fn validate_mapping(mapping: &ColumnMapping, columns: usize) -> Result<(), String> {
    if !mapping.fields.contains_key(&Field::Date) {
        return Err("映射缺少交易日期列".to_string());
    }
    if !mapping.fields.contains_key(&Field::Symbol)
        && !mapping.fields.contains_key(&Field::OptionSymbol)
    {
        return Err("映射缺少标的代码或期权合约代码列".to_string());
    }
    if !mapping.fields.contains_key(&Field::Kind) && !mapping.fields.contains_key(&Field::Action) {
        return Err("映射缺少交易类型或方向列".to_string());
    }
    for (field, index) in &mapping.fields {
        if *index >= columns {
            return Err(format!(
                "字段{}指向第 {} 列，但文件只有 {} 列",
                field_label(*field),
                index + 1,
                columns
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Cell normalization
// ---------------------------------------------------------------------------

pub fn parse_date_cell(raw: &str, format: DateFormat) -> Result<(String, Option<String>), String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("缺少日期".to_string());
    }
    let chinese = text.replace(['年', '月'], "-").replace(['日', ' '], "");
    let hyphen = format_description!("[year]-[month]-[day]");
    let hyphen_any = format_description!("[year]-[month padding:none]-[day padding:none]");
    let slash = format_description!("[year]/[month padding:none]/[day padding:none]");
    let american = format_description!("[month padding:none]/[day padding:none]/[year]");
    let attempt = |value: &str, descriptor: &[FormatItem<'_>]| -> Option<Date> {
        Date::parse(value, descriptor).ok()
    };

    let (parsed, warning) = match format {
        DateFormat::YearMonthDay => (
            attempt(text, hyphen)
                .or_else(|| attempt(text, hyphen_any))
                .or_else(|| attempt(text, slash)),
            None,
        ),
        DateFormat::MonthDayYear => (attempt(text, american), None),
        DateFormat::Chinese => (attempt(&chinese, hyphen_any), None),
        DateFormat::Auto => {
            if let Some(date) = attempt(text, hyphen) {
                (Some(date), None)
            } else if let Some(date) = attempt(text, hyphen_any) {
                (Some(date), None)
            } else if let Some(date) = attempt(text, slash) {
                (Some(date), None)
            } else if let Some(date) = attempt(&chinese, hyphen_any) {
                (Some(date), None)
            } else if let Some(date) = attempt(text, american) {
                (
                    Some(date),
                    Some("按月/日/年解析日期，请确认无误。".to_string()),
                )
            } else {
                (None, None)
            }
        }
    };
    match parsed {
        Some(date) => Ok((format_date(date), warning)),
        None => Err(format!("无法识别日期 `{raw}`")),
    }
}

fn format_date(date: Date) -> String {
    date.format(format_description!("[year]-[month]-[day]"))
        .unwrap_or_else(|_| date.to_string())
}

/// Schwab tags some rows as `MM/DD/YYYY as of MM/DD/YYYY`; the date after
/// "as of" is the effective trade date the ledger should record.
fn schwab_effective_date(raw: &str) -> &str {
    const MARKER: &str = " as of ";
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().find(MARKER) {
        Some(position) => trimmed[position + MARKER.len()..].trim(),
        None => trimmed,
    }
}

pub fn parse_number(raw: &str) -> Result<f64, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("缺少数值".to_string());
    }
    let mut body = text.to_string();
    let mut negative = false;
    if body.starts_with('(') && body.ends_with(')') {
        negative = true;
        body = body[1..body.len() - 1].to_string();
    }
    if let Some(stripped) = body.strip_prefix('-') {
        negative = !negative;
        body = stripped.to_string();
    } else if let Some(stripped) = body.strip_prefix('+') {
        body = stripped.to_string();
    }
    body = body.replace('，', ",");
    let commas = body.matches(',').count();
    let dots = body.matches('.').count();
    if commas > 0 && dots > 0 {
        let comma_last = body.rfind(',').unwrap();
        let dot_last = body.rfind('.').unwrap();
        let decimals = body.len() - comma_last.max(dot_last) - 1;
        if comma_last > dot_last && decimals <= 2 {
            body = body.replace('.', "");
            let position = body.rfind(',').unwrap();
            body.replace_range(position..position + 1, ".");
            body = body.replace(',', "");
        } else {
            body = body.replace(',', "");
        }
    } else if commas == 1 {
        let position = body.rfind(',').unwrap();
        let decimals = body.len() - position - 1;
        if decimals > 0 && decimals <= 2 {
            body.replace_range(position..position + 1, ".");
        } else {
            body = body.replace(',', "");
        }
    }
    let cleaned: String = body
        .chars()
        .filter(|ch| {
            !matches!(
                ch,
                '$' | '¥' | '€' | '£' | ' ' | '\u{a0}' | '\'' | ',' | '%'
            )
        })
        .collect();
    if cleaned.is_empty() {
        return Err(format!("无法识别数值 `{raw}`"));
    }
    let value: f64 = cleaned
        .parse()
        .map_err(|_| format!("无法识别数值 `{raw}`"))?;
    if !value.is_finite() {
        return Err(format!("数值不是有限数 `{raw}`"));
    }
    Ok(if negative { -value } else { value })
}

fn optional_number(cells: &[String], mapping: &ColumnMapping, field: Field) -> Option<String> {
    cell(cells, mapping, field).map(str::to_string)
}

// ---------------------------------------------------------------------------
// Option symbols and action text
// ---------------------------------------------------------------------------

pub fn parse_occ_symbol(raw: &str) -> Option<OccOption> {
    let compact: String = raw
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    if compact.len() < 16 || !compact.is_ascii() {
        return None;
    }
    let split = compact.len() - 15;
    let tail = &compact[split..];
    let bytes = tail.as_bytes();
    if !bytes[..6].iter().all(u8::is_ascii_digit)
        || !matches!(bytes[6], b'C' | b'P')
        || !bytes[7..].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let underlying = compact[..split].to_string();
    if underlying.is_empty() {
        return None;
    }
    let year: i32 = format!("20{}", &tail[0..2]).parse().ok()?;
    let month = Month::try_from(tail[2..4].parse::<u8>().ok()?).ok()?;
    let day: u8 = tail[4..6].parse().ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let strike = tail[7..15].parse::<u64>().ok()? as f64 / 1000.0;
    Some(OccOption {
        underlying,
        expiry: format_date(date),
        strike,
        right: (bytes[6] as char).to_string(),
    })
}

/// Schwab's Symbol column spells options as `SOXL 12/24/2026 25.00 P`
/// instead of OCC codes.
fn parse_schwab_option_symbol(raw: &str) -> Option<OccOption> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.len() != 4 {
        return None;
    }
    let underlying = tokens[0].to_ascii_uppercase();
    if underlying.is_empty()
        || !underlying
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '/'))
    {
        return None;
    }
    let (expiry, _) = parse_date_cell(tokens[1], DateFormat::MonthDayYear).ok()?;
    let strike = parse_number(tokens[2]).ok()?;
    if strike <= 0.0 {
        return None;
    }
    let right = normalize_right(tokens[3])?;
    Some(OccOption {
        underlying,
        expiry,
        strike,
        right,
    })
}

pub fn kind_from_action(text: &str, has_contract: bool) -> ActionResult {
    let normalized = normalize_action(text);
    if normalized.is_empty() {
        return ActionResult::Unknown(text.trim().to_string());
    }
    // A plain "buy"/"sell" column is direction-only: which event it means
    // depends on whether the row names an option contract. Firstrade's Chinese
    // export uses exactly this shape (交易类别 = 卖出 / 买进).
    let plain_buy = if has_contract {
        "option_close"
    } else {
        "shares_buy"
    };
    let plain_sell = if has_contract {
        "option_open_short"
    } else {
        "shares_sell"
    };
    let kind =
        match normalized.as_str() {
            "option_open_short" | "sto" | "sell to open" | "selltoopen" | "卖出开仓" | "卖开" => {
                Some("option_open_short")
            }
            "option_close" | "btc" | "buy to close" | "buytoclose" | "买入平仓" | "买平" => {
                Some("option_close")
            }
            "option_expire" | "expired" | "expire" | "expiration" | "到期" | "作废"
            | "到期作废" => Some("option_expire"),
            "option_assign" | "assigned" | "assignment" | "exercise" | "指派" | "行权"
            | "被指派" => Some("option_assign"),
            "shares_buy" => Some("shares_buy"),
            "shares_sell" => Some("shares_sell"),
            "buy" | "bought" | "买入" | "买" | "买进" => Some(plain_buy),
            "sell" | "sold" | "卖出" | "卖" => Some(plain_sell),
            "dividend" | "dividends" | "cash dividend" | "分红" | "股息" | "红利" => {
                Some("dividend")
            }
            "fee" | "fees" | "commission" | "费用" | "手续费" | "佣金" => Some("fee"),
            "interest" | "利息" | "利息收入" | "融资利息" | "margin interest" => {
                Some("interest")
            }
            "adjustment" | "adjust" | "调整" | "现金调整" => Some("adjustment"),
            "cash_deposit" | "deposit" | "cash deposit" | "transfer in" | "入金" | "存入"
            | "存款" | "转入" => Some("cash_deposit"),
            "cash_withdrawal" | "withdrawal" | "withdraw" | "cash withdrawal" | "transfer out"
            | "出金" | "取出" | "取款" | "转出" => Some("cash_withdrawal"),
            "buy to open" | "bto" | "买入开仓" | "sell to close" | "stc" | "卖出平仓" => {
                return ActionResult::Unsupported(format!("暂不支持做多期权操作 `{}`", text.trim()))
            }
            _ => None,
        };
    match kind {
        Some(kind) => ActionResult::Kind(kind),
        None => ActionResult::Unknown(text.trim().to_string()),
    }
}

fn normalize_action(value: &str) -> String {
    let mut out = String::new();
    for word in value.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

fn is_option_kind(kind: &str) -> bool {
    kind.starts_with("option_")
}

fn is_cash_kind(kind: &str) -> bool {
    matches!(kind, "cash_deposit" | "cash_withdrawal")
}

fn is_account_kind(kind: &str) -> bool {
    is_cash_kind(kind) || kind == "interest"
}

// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

fn cell<'a>(cells: &'a [String], mapping: &ColumnMapping, field: Field) -> Option<&'a str> {
    mapping
        .fields
        .get(&field)
        .and_then(|index| cells.get(*index))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

pub fn parse_document(
    text: &str,
    delimiter: Option<Delimiter>,
    has_header: Option<bool>,
) -> Result<ParsedDocument, String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!("CSV 超过 {} MB 上限", MAX_TEXT_BYTES / 1024 / 1024));
    }
    let delimiter = delimiter.unwrap_or_else(|| detect_delimiter(text));
    let records = parse_csv(text, delimiter.as_char())?;
    let first = records.first().cloned().ok_or("CSV 没有内容")?;
    let columns = records
        .iter()
        .map(|record| record.cells.len())
        .max()
        .unwrap_or(0);
    let detected_header = looks_like_header(&first.cells);
    let use_header = has_header.unwrap_or(detected_header);
    let mut warnings = Vec::new();

    let (headers, data, header_line) = if use_header {
        (first.cells.clone(), records[1..].to_vec(), first.line)
    } else {
        (
            (1..=columns).map(|index| format!("列 {index}")).collect(),
            records.clone(),
            0,
        )
    };
    if data.is_empty() {
        warnings.push("CSV 只有表头，没有数据行。".to_string());
    }
    if detected_header != use_header {
        warnings.push(if use_header {
            "已按首行是表头解析。".to_string()
        } else {
            "已按首行是数据解析；如果首行其实是表头，请在映射中启用。".to_string()
        });
    }
    let signature = header_signature(&headers);
    Ok(ParsedDocument {
        headers,
        records: data,
        delimiter,
        signature,
        header_line,
        has_header: use_header,
        warnings,
    })
}

fn is_blank(cells: &[String]) -> bool {
    cells.iter().all(|cell| cell.trim().is_empty())
}

fn looks_like_header(cells: &[String]) -> bool {
    if cells.is_empty() || is_blank(cells) {
        return false;
    }
    if cells
        .iter()
        .any(|cell| !alias_fields(cell, None).is_empty())
    {
        return true;
    }
    let first = cells.first().map(String::as_str).unwrap_or("");
    if parse_date_cell(first, DateFormat::Auto).is_ok() {
        return false;
    }
    cells
        .iter()
        .any(|cell| cell.trim().chars().any(|ch| ch.is_alphabetic()))
}

#[cfg(test)]
pub fn normalize_row(
    row_number: u32,
    line: u32,
    cells: &[String],
    mapping: &ColumnMapping,
) -> CandidateRow {
    normalize_row_with_broker(row_number, line, cells, mapping, BrokerFormat::Generic)
}

fn normalize_row_with_broker(
    row_number: u32,
    line: u32,
    cells: &[String],
    mapping: &ColumnMapping,
    broker: BrokerFormat,
) -> CandidateRow {
    let mut warnings: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    let date_cell = cell(cells, mapping, Field::Date).map(|value| match broker {
        BrokerFormat::Schwab => schwab_effective_date(value),
        BrokerFormat::Generic => value,
    });
    let date = match date_cell {
        Some(value) => match parse_date_cell(value, mapping.date_format) {
            Ok((date, warning)) => {
                if let Some(warning) = warning {
                    warnings.push(warning);
                }
                Some(date)
            }
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => {
            errors.push("缺少交易日期".to_string());
            None
        }
    };

    let parse_option = |raw: &str| {
        parse_occ_symbol(raw).or_else(|| match broker {
            BrokerFormat::Schwab => parse_schwab_option_symbol(raw),
            BrokerFormat::Generic => None,
        })
    };
    let option_occ = cell(cells, mapping, Field::OptionSymbol).and_then(parse_option);
    let symbol_cell = cell(cells, mapping, Field::Symbol);
    let symbol_occ = symbol_cell.and_then(parse_option);
    let symbol_is_occ = symbol_occ.is_some();
    // Brokers such as Firstrade put the OCC code in the same column as the
    // ticker (代号), so parse it first and fall back to the plain symbol.
    let occ = option_occ.or(symbol_occ);
    let mut symbol = if symbol_is_occ {
        occ.as_ref()
            .map(|occ| occ.underlying.clone())
            .unwrap_or_default()
    } else {
        symbol_cell
            .map(|value| value.trim().to_ascii_uppercase())
            .unwrap_or_default()
    };
    let mut expiry = None;
    let mut strike = None;
    let mut right = None;

    if let Some(occ) = &occ {
        if symbol.is_empty() {
            symbol = occ.underlying.clone();
        }
        expiry = Some(occ.expiry.clone());
        strike = Some(occ.strike);
        right = Some(occ.right.clone());
        if let Some(explicit) = cell(cells, mapping, Field::Expiry) {
            if parse_date_cell(explicit, DateFormat::Auto)
                .map(|(value, _)| value != occ.expiry)
                .unwrap_or(false)
            {
                warnings.push("合约代码的到期日与到期日列不一致，已采用合约代码。".to_string());
            }
        }
    } else {
        let expiry_raw = cell(cells, mapping, Field::Expiry).map(str::to_string);
        let strike_raw = cell(cells, mapping, Field::Strike).map(str::to_string);
        let right_raw = cell(cells, mapping, Field::Right).map(str::to_string);
        match (expiry_raw, strike_raw, right_raw) {
            (None, None, None) => {}
            (Some(expiry_raw), Some(strike_raw), Some(right_raw)) => {
                match parse_date_cell(&expiry_raw, DateFormat::Auto) {
                    Ok((value, _)) => expiry = Some(value),
                    Err(error) => errors.push(format!("到期日：{error}")),
                }
                match parse_number(&strike_raw) {
                    Ok(value) if value > 0.0 => strike = Some(value),
                    Ok(_) => errors.push("行权价必须大于零".to_string()),
                    Err(error) => errors.push(format!("行权价：{error}")),
                }
                match normalize_right(&right_raw) {
                    Some(value) => right = Some(value),
                    None => errors.push(format!("无法识别看涨/看跌 `{right_raw}`")),
                }
            }
            _ => errors.push("期权合约需要到期日、行权价、看涨/看跌三列齐全".to_string()),
        }
    }

    let has_contract = expiry.is_some() && strike.is_some() && right.is_some();

    let note = cell(cells, mapping, Field::Note).map(str::to_string);
    let kind_cell = cell(cells, mapping, Field::Kind).map(str::to_string);
    let action_cell = cell(cells, mapping, Field::Action).map(str::to_string);
    let mut kind = match kind_cell.as_deref().or(action_cell.as_deref()) {
        Some(text) => match kind_from_action(text, has_contract) {
            ActionResult::Kind(kind) => Some(kind),
            ActionResult::Unsupported(message) => {
                errors.push(message);
                None
            }
            ActionResult::Unknown(text) => {
                errors.push(format!("无法识别交易类型 `{text}`"));
                None
            }
        },
        None => {
            errors.push("缺少交易类型或方向列".to_string());
            None
        }
    };
    // Firstrade's Chinese export only says 买进 / 卖出 in the action column and
    // puts OPEN / CLOSING / ASSIGNED / EXPIRED in the description.
    if has_contract && kind_cell.is_none() {
        if let (Some(note), Some(action)) = (note.as_deref(), action_cell.as_deref()) {
            let plain_direction = matches!(
                normalize_action(action).as_str(),
                "买进" | "买入" | "买" | "卖出" | "卖" | "buy" | "sell" | "bought" | "sold"
            );
            if plain_direction {
                let upper = note.to_uppercase();
                if upper.contains("ASSIGN") || note.contains("指派") || note.contains("行权") {
                    kind = Some("option_assign");
                } else if upper.contains("EXPIRE") || note.contains("到期作废") {
                    kind = Some("option_expire");
                }
            }
        }
    }

    let account_kind = kind.is_some_and(is_account_kind);
    if let Some(kind) = kind {
        if is_option_kind(kind) && !has_contract {
            errors.push("期权类型缺少到期日、行权价或看涨/看跌".to_string());
        }
        if account_kind && has_contract {
            errors.push("入金 / 出金 / 利息行不应带期权合约，请检查列映射".to_string());
        } else if !is_option_kind(kind) && !account_kind && has_contract {
            errors.push("股票、分红或费用行不应带期权合约，请检查列映射".to_string());
        }
    }
    if account_kind {
        if !symbol.is_empty() {
            warnings.push("入金 / 出金 / 利息是账户级交易，标的代码列已忽略。".to_string());
            symbol.clear();
        }
    } else if kind == Some("fee") && symbol.is_empty() {
        // A fee without a symbol is an account-level fee.
    } else if symbol.is_empty() {
        errors.push("缺少标的代码".to_string());
    }

    let mut qty = match optional_number(cells, mapping, Field::Qty) {
        Some(raw) => match parse_number(&raw) {
            Ok(value) if value.fract().abs() < 1e-9 => {
                // Broker exports often sign the quantity (sells negative). Only
                // flag it when the sign contradicts the trade direction.
                if value < 0.0 && !matches!(kind, Some("option_open_short" | "shares_sell")) {
                    warnings.push("数量为负，已取绝对值。".to_string());
                }
                if value.abs() > f64::from(u32::MAX) {
                    errors.push("数量超出范围".to_string());
                    0
                } else {
                    value.abs() as u32
                }
            }
            Ok(_) => {
                errors.push("数量必须是整数".to_string());
                0
            }
            Err(error) => {
                errors.push(format!("数量：{error}"));
                0
            }
        },
        None => 0,
    };
    if qty == 0
        && matches!(
            kind,
            Some(kind)
                if !matches!(
                    kind,
                    "fee" | "adjustment" | "interest" | "cash_deposit" | "cash_withdrawal"
                )
        )
    {
        errors.push("数量必须大于零".to_string());
    }

    let mut price = match optional_number(cells, mapping, Field::Price) {
        Some(raw) => match parse_number(&raw) {
            Ok(value) => {
                if value < 0.0 {
                    warnings.push("价格为负，已取绝对值。".to_string());
                }
                Some(value.abs())
            }
            Err(error) => {
                errors.push(format!("价格：{error}"));
                None
            }
        },
        None => None,
    };
    let mut fees = match optional_number(cells, mapping, Field::Fees) {
        Some(raw) => match parse_number(&raw) {
            Ok(value) => {
                if value < 0.0 {
                    warnings.push("费用为负，已按绝对值记账。".to_string());
                }
                value.abs()
            }
            Err(error) => {
                errors.push(format!("费用：{error}"));
                0.0
            }
        },
        None => 0.0,
    };
    let parsed_multiplier = match optional_number(cells, mapping, Field::Multiplier) {
        Some(raw) => match parse_number(&raw) {
            Ok(value) if value.fract().abs() < 1e-9 && (1.0..=1_000_000.0).contains(&value) => {
                value as u32
            }
            Ok(_) => {
                errors.push("乘数必须是 1–1,000,000 的整数".to_string());
                100
            }
            Err(error) => {
                errors.push(format!("乘数：{error}"));
                100
            }
        },
        None => 100,
    };
    let multiplier = if kind.is_some_and(is_option_kind) {
        parsed_multiplier
    } else {
        100
    };
    let mut amount = match optional_number(cells, mapping, Field::Amount) {
        Some(raw) => match parse_number(&raw) {
            Ok(value) => Some(value),
            Err(error) => {
                errors.push(format!("金额：{error}"));
                None
            }
        },
        None => None,
    };

    // Firstrade's Chinese export has no fee column: the cash amount is already
    // net of regulatory fees, so recover a small fee from the difference
    // between gross consideration and the reported amount.
    if !mapping.fields.contains_key(&Field::Fees)
        && matches!(
            kind,
            Some("option_open_short" | "option_close" | "shares_buy" | "shares_sell")
        )
    {
        if let (Some(unit_price), Some(total)) = (price, amount) {
            if qty > 0 && total != 0.0 {
                let units = f64::from(qty)
                    * if kind.is_some_and(is_option_kind) {
                        f64::from(multiplier)
                    } else {
                        1.0
                    };
                let gross = unit_price * units;
                let inferred = (gross - total.abs()).abs();
                if inferred > 1e-6 && inferred <= gross.max(1.0) * 0.5 {
                    fees = (inferred * 100.0).round() / 100.0;
                }
            }
        }
    }

    if let Some(kind) = kind {
        if price.is_none() && qty > 0 {
            if let Some(total) = amount {
                let total = total.abs();
                let derived = if is_option_kind(kind) {
                    total / (f64::from(qty) * f64::from(multiplier))
                } else {
                    total / f64::from(qty)
                };
                price = Some(derived);
                warnings.push("价格由金额反推。".to_string());
            }
        }
        match kind {
            "option_expire" => {
                if price.unwrap_or(0.0) > 0.0 || fees > 0.0 {
                    warnings.push("到期作废不产生现金，价格与费用已清零。".to_string());
                }
                price = Some(0.0);
                amount = Some(0.0);
            }
            "option_assign" => {
                if price.unwrap_or(0.0) > 0.0 {
                    warnings.push("指派行不记权利金，价格已清零。".to_string());
                }
                price = Some(0.0);
                amount = Some(0.0);
            }
            "cash_deposit" | "cash_withdrawal" => {
                match amount {
                    Some(value) if value > 0.0 => {}
                    Some(value) if value < 0.0 => {
                        if kind == "cash_deposit" {
                            errors.push("入金金额不能为负数；出金请改用「出金」类型".to_string());
                        } else {
                            warnings.push("出金金额为负，已按绝对值记账。".to_string());
                            amount = Some(value.abs());
                        }
                    }
                    Some(_) => errors.push("入金 / 出金金额必须大于 0".to_string()),
                    None => errors.push("入金 / 出金行需要金额列".to_string()),
                }
                if price.unwrap_or(0.0) != 0.0 || fees != 0.0 {
                    warnings.push("入金 / 出金不产生价格、数量或费用，已清零。".to_string());
                }
                qty = 0;
                price = Some(0.0);
                fees = 0.0;
            }
            "fee" | "adjustment" => {
                if amount.is_none() {
                    errors.push("费用或调整行需要金额列".to_string());
                }
                if kind == "fee" {
                    if let Some(value) = amount {
                        if value < 0.0 {
                            warnings.push("费用金额为负，已按绝对值记账。".to_string());
                            amount = Some(value.abs());
                        }
                    }
                }
            }
            "interest" => {
                match amount {
                    Some(value) if value != 0.0 => {}
                    Some(_) => errors.push("利息金额不能为 0".to_string()),
                    None => errors.push("利息行需要金额列".to_string()),
                }
                if qty != 0 || price.unwrap_or(0.0) != 0.0 || fees != 0.0 {
                    warnings.push("利息是账户级交易，数量、价格与费用已清零。".to_string());
                }
                qty = 0;
                price = Some(0.0);
                fees = 0.0;
            }
            "dividend" if qty == 0 => {
                errors.push("分红需要持股数量列".to_string());
            }
            _ => {}
        }
        if matches!(kind, "shares_buy" | "shares_sell") && price.unwrap_or(0.0) <= 0.0 {
            errors.push("股票买卖价格必须大于零".to_string());
        }
        if is_option_kind(kind) && price.is_none() {
            errors.push("期权行缺少价格".to_string());
        }
    }

    let event = if errors.is_empty() {
        Some(CandidateEvent {
            date: date.unwrap_or_default(),
            kind: kind.unwrap_or_default().to_string(),
            symbol,
            qty,
            price: price.unwrap_or(0.0),
            fees,
            amount: amount.unwrap_or(0.0),
            expiry: if account_kind { None } else { expiry },
            strike: if account_kind { None } else { strike },
            right: if account_kind { None } else { right },
            multiplier,
            note,
        })
    } else {
        None
    };
    let status = if !errors.is_empty() {
        RowStatus::Error
    } else if !warnings.is_empty() {
        RowStatus::Warning
    } else {
        RowStatus::Ok
    };
    let messages = warnings
        .into_iter()
        .chain(errors.into_iter().map(|error| format!("错误：{error}")))
        .collect::<Vec<_>>();
    CandidateRow {
        row_number,
        line,
        status,
        messages,
        cells: cells.to_vec(),
        raw: excerpt(cells),
        event,
        selected_by_default: status != RowStatus::Error,
    }
}

fn normalize_right(raw: &str) -> Option<String> {
    match raw.trim().to_lowercase().as_str() {
        "p" | "put" | "看跌" | "认沽" | "卖权" => Some("P".to_string()),
        "c" | "call" | "看涨" | "认购" | "买权" => Some("C".to_string()),
        _ => None,
    }
}

fn excerpt(cells: &[String]) -> String {
    let joined = cells.join(",");
    if joined.chars().count() <= 200 {
        joined
    } else {
        joined.chars().take(200).collect::<String>() + "…"
    }
}

/// An open short option position available for matching an assignment row
/// reported as a stock trade by some brokers (Firstrade puts the share
/// purchase in the statement but not the option assignment itself).
#[derive(Debug, Clone, PartialEq)]
pub struct OpenOption {
    pub symbol: String,
    pub expiry: String,
    /// Date the position was opened, so an assignment cannot match a later lot.
    pub opened_at: String,
    pub strike: f64,
    pub right: String,
    pub multiplier: u32,
    pub qty: u32,
}

impl OpenOption {
    pub fn from_contract(
        contract: &wheel_core::OptionContract,
        opened_at: time::Date,
        qty: u32,
    ) -> Self {
        Self {
            symbol: contract.underlying.clone(),
            expiry: format_date(contract.expiry),
            opened_at: format_date(opened_at),
            strike: contract.strike,
            right: contract.right.as_str().to_string(),
            multiplier: contract.multiplier,
            qty,
        }
    }
}

fn strike_label(strike: f64) -> String {
    if (strike.fract()).abs() < f64::EPSILON {
        format!("{strike:.0}")
    } else {
        format!("{strike:.2}")
    }
}

fn is_assignment_note(note: &str) -> bool {
    let upper = note.to_uppercase();
    ["ASSIGN", "指派", "行权", "EXERCIS"]
        .iter()
        .any(|word| upper.contains(word))
}

fn contract_matches(event: &CandidateEvent, open: &OpenOption) -> bool {
    match (
        event.expiry.as_deref(),
        event.strike,
        event.right.as_deref(),
    ) {
        (Some(expiry), Some(strike), Some(right)) => {
            open.symbol.eq_ignore_ascii_case(&event.symbol)
                && open.expiry == expiry
                && (open.strike - strike).abs() < 0.005
                && open.right.eq_ignore_ascii_case(right)
                && open.multiplier == event.multiplier
        }
        _ => false,
    }
}

fn same_contract(left: &OpenOption, right: &OpenOption) -> bool {
    left.symbol.eq_ignore_ascii_case(&right.symbol)
        && left.expiry == right.expiry
        && (left.strike - right.strike).abs() < 0.005
        && left.right.eq_ignore_ascii_case(&right.right)
        && left.multiplier == right.multiplier
}

/// Merge a newly opened contract into the open list. The same contract may be
/// open in the ledger and again in the statement being imported; keeping two
/// identical entries would make an assignment look ambiguous.
fn push_open_option(open: &mut Vec<OpenOption>, option: OpenOption) {
    if let Some(existing) = open
        .iter_mut()
        .find(|position| same_contract(position, &option))
    {
        existing.qty = existing.qty.saturating_add(option.qty);
        if option.opened_at < existing.opened_at {
            existing.opened_at = option.opened_at;
        }
        return;
    }
    open.push(option);
}

fn consume_open_options(open: &mut Vec<OpenOption>, event: &CandidateEvent) {
    if let Some(position) = open
        .iter_mut()
        .find(|position| contract_matches(event, position))
    {
        position.qty = position.qty.saturating_sub(event.qty);
    }
    open.retain(|position| position.qty > 0);
}

struct FileAssignment {
    symbol: String,
    date: String,
    strike: f64,
    right: String,
    shares: u32,
}

/// Broker exports (Schwab, and Firstrade's explicit assignment rows) report
/// the option assignment and the resulting share trade as two rows; the share
/// row must not create a second assignment or a second share lot.
fn mark_covered_share_row(
    row: &mut CandidateRow,
    event: &CandidateEvent,
    file_assignments: &[FileAssignment],
) -> bool {
    let buying = event.kind == "shares_buy";
    let wanted_right = if buying { "P" } else { "C" };
    let covered = file_assignments.iter().any(|assignment| {
        assignment.symbol.eq_ignore_ascii_case(&event.symbol)
            && assignment.date == event.date
            && assignment.right == wanted_right
            && (assignment.strike - event.price).abs() < 0.005
            && assignment.shares >= event.qty
    });
    if covered {
        row.status = RowStatus::Duplicate;
        row.selected_by_default = false;
        row.messages.push(format!(
            "本文件已有同日的期权指派记录，该股票{}行默认不导入，以免重复计算持股。",
            if buying { "买入" } else { "卖出" }
        ));
    }
    covered
}

/// A stock trade tagged `ASSIGNED` is really the share leg of an option
/// assignment; convert it when exactly one open contract fits so the ledger
/// closes the option and books the shares at the strike in one event.
fn match_assignment_row(
    rows: &mut [CandidateRow],
    index: usize,
    open: &mut Vec<OpenOption>,
    file_assignments: &[FileAssignment],
) {
    let Some(event) = rows[index].event.clone() else {
        return;
    };
    if mark_covered_share_row(&mut rows[index], &event, file_assignments) {
        return;
    }
    let buying = event.kind == "shares_buy";
    let wanted_right = if buying { "P" } else { "C" };
    let candidates: Vec<usize> = open
        .iter()
        .enumerate()
        .filter(|(_, position)| {
            position.qty > 0
                && position.symbol.eq_ignore_ascii_case(&event.symbol)
                && position.right == wanted_right
                && position.opened_at.as_str() <= event.date.as_str()
                && position.expiry.as_str() >= event.date.as_str()
                && (position.strike - event.price).abs() < 0.005
                && position.multiplier > 0
                && event.qty % position.multiplier == 0
                && event.qty / position.multiplier > 0
                && position.qty >= event.qty / position.multiplier
        })
        .map(|(position, _)| position)
        .collect();

    match candidates.as_slice() {
        [] => {
            rows[index].status = RowStatus::Error;
            rows[index].selected_by_default = false;
            rows[index].messages.push(format!(
                "该行标注 ASSIGNED，但未找到可匹配的未平仓 {}：需要同标的、行权价 {}、到期日不早于 {}、手数足够。请先补记对应的卖 {}，或把类型改为股票{}。",
                if buying { "Put" } else { "Call" },
                strike_label(event.price),
                event.date,
                if buying { "Put" } else { "Call" },
                if buying { "买入" } else { "卖出" },
            ));
        }
        [only] => {
            let position = open[*only].clone();
            let contracts = event.qty / position.multiplier;
            let mut converted = event;
            converted.kind = "option_assign".to_string();
            converted.qty = contracts;
            converted.price = 0.0;
            converted.amount = 0.0;
            converted.expiry = Some(position.expiry.clone());
            converted.strike = Some(position.strike);
            converted.right = Some(position.right.clone());
            converted.multiplier = position.multiplier;
            rows[index].messages.push(format!(
                "已匹配未平仓合约 {} {} {}{}，按指派 {} 手导入。",
                position.symbol,
                position.expiry,
                strike_label(position.strike),
                position.right,
                contracts
            ));
            rows[index].event = Some(converted);
            open[*only].qty = open[*only].qty.saturating_sub(contracts);
            open.retain(|position| position.qty > 0);
        }
        _ => {
            let names = candidates
                .iter()
                .map(|position| {
                    format!(
                        "{} {}{}",
                        open[*position].expiry,
                        strike_label(open[*position].strike),
                        open[*position].right
                    )
                })
                .collect::<Vec<_>>()
                .join("、");
            rows[index].status = RowStatus::Error;
            rows[index].selected_by_default = false;
            rows[index].messages.push(format!(
                "该行标注 ASSIGNED，但匹配到多个未平仓合约：{names}；请手工改为对应的指派记录。"
            ));
        }
    }
}

/// Replay the candidate rows in date order to keep track of open contracts,
/// then upgrade stock rows flagged `ASSIGNED` into assignment events.
fn apply_assignments(rows: &mut [CandidateRow], open_options: &[OpenOption], broker: BrokerFormat) {
    let mut open = open_options.to_vec();
    let file_assignments: Vec<FileAssignment> = rows
        .iter()
        .filter_map(|row| {
            let event = row.event.as_ref()?;
            if event.kind != "option_assign" {
                return None;
            }
            let (Some(strike), Some(right)) = (event.strike, event.right.clone()) else {
                return None;
            };
            Some(FileAssignment {
                symbol: event.symbol.clone(),
                date: event.date.clone(),
                strike,
                right,
                shares: event.qty.saturating_mul(event.multiplier),
            })
        })
        .collect();
    let mut order: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.event.is_some())
        .map(|(index, _)| index)
        .collect();
    order.sort_by(|&left, &right| {
        let left_event = rows[left].event.as_ref().unwrap();
        let right_event = rows[right].event.as_ref().unwrap();
        left_event
            .date
            .cmp(&right_event.date)
            .then(rows[left].row_number.cmp(&rows[right].row_number))
    });

    for index in order {
        let Some(event) = rows[index].event.clone() else {
            continue;
        };
        match event.kind.as_str() {
            "option_open_short" => {
                if let (Some(expiry), Some(strike), Some(right)) =
                    (event.expiry.clone(), event.strike, event.right.clone())
                {
                    push_open_option(
                        &mut open,
                        OpenOption {
                            symbol: event.symbol.clone(),
                            expiry,
                            opened_at: event.date.clone(),
                            strike,
                            right,
                            multiplier: event.multiplier,
                            qty: event.qty,
                        },
                    );
                }
            }
            "option_close" | "option_expire" | "option_assign" => {
                consume_open_options(&mut open, &event);
            }
            "shares_buy" | "shares_sell" => {
                let assignment_note = event.note.as_deref().is_some_and(is_assignment_note);
                // Schwab labels the share leg with the company name, not
                // ASSIGNED, so pair it with the file's Assigned row by contract.
                let covered = broker == BrokerFormat::Schwab
                    && mark_covered_share_row(&mut rows[index], &event, &file_assignments);
                if !covered && assignment_note {
                    match_assignment_row(rows, index, &mut open, &file_assignments);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
fn build_preview(
    document: &ParsedDocument,
    mapping: ColumnMapping,
    mapping_source: &str,
    account: &str,
    existing: &BTreeSet<String>,
) -> ImportPreview {
    build_preview_with_positions(
        document,
        mapping,
        mapping_source,
        account,
        existing,
        &[],
        BrokerFormat::Generic,
    )
}

pub fn build_preview_with_positions(
    document: &ParsedDocument,
    mapping: ColumnMapping,
    mapping_source: &str,
    account: &str,
    existing: &BTreeSet<String>,
    open_options: &[OpenOption],
    broker: BrokerFormat,
) -> ImportPreview {
    let mapping = ColumnMapping {
        has_header: Some(document.has_header),
        ..mapping
    };
    let mut rows = Vec::with_capacity(document.records.len());

    for (offset, record) in document.records.iter().enumerate() {
        if is_blank(&record.cells) {
            continue;
        }
        rows.push(normalize_row_with_broker(
            offset as u32 + 1,
            record.line,
            &record.cells,
            &mapping,
            broker,
        ));
    }

    apply_assignments(&mut rows, open_options, broker);

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut counts = ImportCounts::default();
    for row in &mut rows {
        if let Some(event) = &row.event {
            let fingerprint = fingerprint_candidate(event, account);
            if existing.contains(&fingerprint) {
                row.status = RowStatus::Duplicate;
                row.selected_by_default = false;
                row.messages
                    .push("与账本已有记录重复，默认不导入。".to_string());
            } else if !seen.insert(fingerprint) {
                row.status = RowStatus::Duplicate;
                row.selected_by_default = false;
                row.messages
                    .push("与本文件前面的记录重复，默认不导入。".to_string());
            }
        }
        match row.status {
            RowStatus::Ok => counts.ok += 1,
            RowStatus::Warning => counts.warning += 1,
            RowStatus::Duplicate => counts.duplicate += 1,
            RowStatus::Error => counts.error += 1,
        }
        if row.selected_by_default {
            counts.selected += 1;
        }
        counts.total += 1;
    }

    let mut warnings = document.warnings.clone();
    // Reports are committed in file order within a date. A same-day roll must
    // close the old contract before opening the new one, so call that out
    // before the user commits a file whose rows are the other way around.
    let mut same_day: BTreeMap<(&str, &str), (bool, bool)> = BTreeMap::new();
    for row in &rows {
        if matches!(row.status, RowStatus::Duplicate | RowStatus::Error) {
            continue;
        }
        let Some(event) = row.event.as_ref() else {
            continue;
        };
        let flags = same_day
            .entry((event.date.as_str(), event.symbol.as_str()))
            .or_default();
        if matches!(
            event.kind.as_str(),
            "option_close" | "option_expire" | "option_assign" | "shares_sell"
        ) {
            flags.0 = true;
        }
        if matches!(event.kind.as_str(), "option_open_short" | "shares_buy") {
            flags.1 = true;
        }
    }
    for ((date, symbol), (closes, opens)) in same_day {
        if closes && opens {
            warnings.push(format!(
                "检测到 {symbol} 在 {date} 同日既有平仓/卖出又有开仓/买入：提交时按文件行序入账，请确认先平后开。"
            ));
        }
    }

    ImportPreview {
        headers: document.headers.clone(),
        signature: document.signature.clone(),
        delimiter: document.delimiter.as_str().to_string(),
        header_line: document.header_line,
        mapping,
        mapping_source: mapping_source.to_string(),
        rows,
        counts,
        warnings,
        replacement: None,
    }
}

// ---------------------------------------------------------------------------
// Fingerprints
// ---------------------------------------------------------------------------

fn canonical_number(value: f64) -> String {
    let mut text = format!("{value:.6}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if text == "-0" {
        "0".to_string()
    } else {
        text
    }
}

#[allow(clippy::too_many_arguments)]
fn fingerprint(
    account: &str,
    date: &str,
    kind: &str,
    symbol: &str,
    expiry: Option<&str>,
    strike: Option<f64>,
    right: Option<&str>,
    multiplier: u32,
    qty: u32,
    price: f64,
    fees: f64,
    amount: f64,
) -> String {
    let mut parts = vec![
        account.to_string(),
        date.to_string(),
        kind.to_string(),
        symbol.to_ascii_uppercase(),
        expiry.unwrap_or_default().to_string(),
        strike.map(canonical_number).unwrap_or_default(),
        right.unwrap_or_default().to_ascii_uppercase(),
        qty.to_string(),
        canonical_number(price),
        canonical_number(fees),
    ];
    // Keep fingerprints written before multiplier and amount support identical.
    if multiplier != 100 {
        parts.push(format!("m{multiplier}"));
    }
    // Fee and adjustment events carry their real value in `amount`; without it
    // two same-day fees for the same symbol would look like duplicates. Other
    // kinds ignore `amount` when stored, so including it there would stop an
    // otherwise identical option/share row from being detected as a duplicate.
    if matches!(
        kind,
        "fee" | "adjustment" | "interest" | "cash_deposit" | "cash_withdrawal"
    ) && amount != 0.0
    {
        parts.push(format!("a{}", canonical_number(amount)));
    }
    let payload = parts.join("\u{1f}");
    format!("{:016x}", fnv1a(payload.as_bytes()))
}

pub fn fingerprint_candidate(event: &CandidateEvent, account: &str) -> String {
    fingerprint(
        account,
        &event.date,
        &event.kind,
        &event.symbol,
        event.expiry.as_deref(),
        event.strike,
        event.right.as_deref(),
        event.multiplier,
        event.qty,
        event.price,
        event.fees,
        event.amount,
    )
}

pub fn fingerprint_existing(event: &Event) -> String {
    let (expiry, strike, right) = match &event.contract {
        Some(contract) => (
            Some(format_date(contract.expiry)),
            Some(contract.strike),
            Some(contract.right.as_str().to_string()),
        ),
        None => (None, None, None),
    };
    fingerprint(
        &event.account_id,
        &format_date(event.occurred_at),
        crate::store::kind_to_str(event.kind),
        &event.symbol,
        expiry.as_deref(),
        strike,
        right.as_deref(),
        event
            .contract
            .as_ref()
            .map_or(100, |contract| contract.multiplier),
        event.qty,
        event.price,
        event.fees,
        event.amount,
    )
}

/// Contract identity used to decide whether a statement supersedes an old row
/// even when the old row's date falls outside the statement's date range.
fn contract_key(symbol: &str, expiry: &str, strike: f64, right: &str) -> String {
    format!(
        "{}|{}|{:.4}|{}",
        symbol.trim().to_ascii_uppercase(),
        expiry.trim(),
        strike,
        right.trim().to_ascii_uppercase()
    )
}

fn candidate_contract_key(event: &CandidateEvent) -> Option<String> {
    let expiry = event.expiry.as_deref()?;
    let strike = event.strike?;
    let right = event.right.as_deref()?;
    Some(contract_key(&event.symbol, expiry, strike, right))
}

fn existing_contract_key(event: &Event) -> Option<String> {
    let contract = event.contract.as_ref()?;
    Some(contract_key(
        &event.symbol,
        &format_date(contract.expiry),
        contract.strike,
        contract.right.as_str(),
    ))
}

/// Which ledger rows a replace-mode import owns.
///
/// The statement owns every row for its symbols inside its date range, and
/// every row for the contracts it names — even outside the range, because a
/// manual row with a wrong date (for example a close recorded weeks late)
/// would otherwise survive and make the imported history replay twice.
#[derive(Debug, Clone, Default)]
pub struct ReplacementScope {
    pub symbols: BTreeSet<String>,
    pub contracts: BTreeSet<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
}

impl ReplacementScope {
    pub fn from_candidates<'a>(events: impl IntoIterator<Item = &'a CandidateEvent>) -> Self {
        let mut scope = Self::default();
        for event in events {
            let symbol = event.symbol.trim().to_ascii_uppercase();
            if symbol.is_empty() {
                continue;
            }
            scope.symbols.insert(symbol);
            if let Some(key) = candidate_contract_key(event) {
                scope.contracts.insert(key);
            }
            let date = event.date.trim();
            if date.is_empty() {
                continue;
            }
            if scope.date_from.as_deref().is_none_or(|value| date < value) {
                scope.date_from = Some(date.to_string());
            }
            if scope.date_to.as_deref().is_none_or(|value| date > value) {
                scope.date_to = Some(date.to_string());
            }
        }
        scope
    }

    fn covers(&self, event: &Event) -> bool {
        if !self
            .symbols
            .contains(&event.symbol.trim().to_ascii_uppercase())
        {
            return false;
        }
        let date = format_date(event.occurred_at);
        let in_range = match (self.date_from.as_deref(), self.date_to.as_deref()) {
            (Some(from), Some(to)) => from <= date.as_str() && date.as_str() <= to,
            _ => false,
        };
        in_range || existing_contract_key(event).is_some_and(|key| self.contracts.contains(&key))
    }

    /// Ids of the ledger rows this scope replaces.
    pub fn targets(&self, existing: &[Event]) -> Vec<String> {
        existing
            .iter()
            .filter(|event| self.covers(event))
            .map(|event| event.id.clone())
            .collect()
    }
}

fn replacement_event(event: &Event) -> ReplacementEvent {
    let (expiry, strike, right) = match &event.contract {
        Some(contract) => (
            Some(format_date(contract.expiry)),
            Some(contract.strike),
            Some(contract.right.as_str().to_string()),
        ),
        None => (None, None, None),
    };
    ReplacementEvent {
        id: event.id.clone(),
        date: format_date(event.occurred_at),
        kind: crate::store::kind_to_str(event.kind).to_string(),
        symbol: event.symbol.clone(),
        expiry,
        strike,
        right,
        qty: event.qty,
        price: event.price,
        fees: event.fees,
        amount: event.amount,
        note: Some(event.note.clone()),
    }
}

/// The ledger rows a replace-mode import would remove.
pub fn replacement_preview(rows: &[CandidateRow], existing: &[Event]) -> ReplacementPreview {
    let scope = ReplacementScope::from_candidates(
        rows.iter()
            .filter(|row| !matches!(row.status, RowStatus::Error))
            .filter_map(|row| row.event.as_ref()),
    );
    let events = existing
        .iter()
        .filter(|event| scope.covers(event))
        .map(replacement_event)
        .collect();
    ReplacementPreview {
        symbols: scope.symbols.iter().cloned().collect(),
        date_from: scope.date_from,
        date_to: scope.date_to,
        events,
    }
}

pub fn sanitize_origin(origin: &str) -> String {
    let cleaned: String = origin
        .chars()
        .filter(|ch| !ch.is_control())
        .take(60)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "CSV".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;
    use wheel_core::{Event, OptionContract, Right};

    fn contract() -> OptionContract {
        OptionContract::new("AAPL", date!(2026 - 02 - 20), 150.0, Right::Put)
    }

    fn mapping() -> ColumnMapping {
        let mut fields = BTreeMap::new();
        fields.insert(Field::Date, 0);
        fields.insert(Field::Action, 1);
        fields.insert(Field::Symbol, 2);
        fields.insert(Field::Qty, 3);
        fields.insert(Field::Price, 4);
        fields.insert(Field::Fees, 5);
        fields.insert(Field::Expiry, 6);
        fields.insert(Field::Strike, 7);
        fields.insert(Field::Right, 8);
        ColumnMapping {
            fields,
            has_header: Some(true),
            ..ColumnMapping::default()
        }
    }

    fn row(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|cell| cell.to_string()).collect()
    }

    #[test]
    fn csv_parser_handles_quotes_newlines_bom_and_crlf() {
        let text =
            "\u{feff}date,symbol\r\n\"2026-01-02\",\"AAPL, INC\"\r\n2026-01-03,\"line1\nline2\"\r\n";
        let records = parse_csv(text, ',').unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[1].cells, row(&["2026-01-02", "AAPL, INC"]));
        assert_eq!(records[2].cells, row(&["2026-01-03", "line1\nline2"]));
        assert_eq!(records[2].line, 3);
    }

    #[test]
    fn delimiter_detection_prefers_semicolon_and_tab() {
        assert_eq!(detect_delimiter("a;b;c\n1;2;3"), Delimiter::Semicolon);
        assert_eq!(detect_delimiter("a\tb\tc\n1\t2\t3"), Delimiter::Tab);
        assert_eq!(detect_delimiter("a,b,c\n1,2,3"), Delimiter::Comma);
        assert_eq!(detect_delimiter("\"a,b\";c\n1;2"), Delimiter::Semicolon);
    }

    #[test]
    fn maps_chinese_headers_and_detects_header_row() {
        let document = parse_document(
            "成交日期,方向,代码,数量,成交价,佣金\n2026-01-02,卖出开仓,AAPL,1,2.00,1.00\n",
            None,
            None,
        )
        .unwrap();
        assert!(document.has_header);
        let (mapping, warnings) = auto_map(&document.headers);
        assert!(warnings.is_empty());
        assert_eq!(mapping.fields.get(&Field::Date), Some(&0));
        assert_eq!(mapping.fields.get(&Field::Action), Some(&1));
        assert_eq!(mapping.fields.get(&Field::Symbol), Some(&2));
        assert_eq!(mapping.fields.get(&Field::Qty), Some(&3));
        assert_eq!(mapping.fields.get(&Field::Price), Some(&4));
        assert_eq!(mapping.fields.get(&Field::Fees), Some(&5));
    }

    #[test]
    fn date_parser_accepts_iso_slash_chinese_and_flags_us_order() {
        assert_eq!(
            parse_date_cell("2026-01-02", DateFormat::Auto).unwrap().0,
            "2026-01-02"
        );
        assert_eq!(
            parse_date_cell("2026/1/2", DateFormat::Auto).unwrap().0,
            "2026-01-02"
        );
        assert_eq!(
            parse_date_cell("2026年1月2日", DateFormat::Auto).unwrap().0,
            "2026-01-02"
        );
        let (value, warning) = parse_date_cell("1/2/2026", DateFormat::Auto).unwrap();
        assert_eq!(value, "2026-01-02");
        assert!(warning.is_some());
        let (value, warning) = parse_date_cell("12/17/2026", DateFormat::MonthDayYear).unwrap();
        assert_eq!(value, "2026-12-17");
        assert!(warning.is_none());
        assert!(parse_date_cell("2026-02-30", DateFormat::Auto).is_err());
    }

    #[test]
    fn number_parser_handles_currency_parentheses_and_nbsp() {
        assert_eq!(parse_number("$1,234.50").unwrap(), 1234.5);
        assert_eq!(parse_number("(1.20)").unwrap(), -1.2);
        assert_eq!(parse_number("1\u{a0}234,5").unwrap(), 1234.5);
        assert_eq!(parse_number("1.234,56").unwrap(), 1234.56);
        assert_eq!(parse_number("-0.75").unwrap(), -0.75);
        assert!(parse_number("abc").is_err());
    }

    #[test]
    fn occ_symbol_parses_compact_and_spaced_forms() {
        let compact = parse_occ_symbol("AAPL260220P00150000").unwrap();
        let spaced = parse_occ_symbol("AAPL 260220 P00150000").unwrap();
        assert_eq!(compact, spaced);
        assert_eq!(compact.underlying, "AAPL");
        assert_eq!(compact.expiry, "2026-02-20");
        assert_eq!(compact.strike, 150.0);
        assert_eq!(compact.right, "P");
        assert!(parse_occ_symbol("AAPL260220X00150000").is_none());
    }

    #[test]
    fn action_text_mapping_covers_common_broker_wording() {
        assert_eq!(
            kind_from_action("Sell to Open", true),
            ActionResult::Kind("option_open_short")
        );
        assert_eq!(
            kind_from_action("卖出开仓", true),
            ActionResult::Kind("option_open_short")
        );
        assert_eq!(
            kind_from_action("BTC", true),
            ActionResult::Kind("option_close")
        );
        assert_eq!(
            kind_from_action("Assigned", true),
            ActionResult::Kind("option_assign")
        );
        assert_eq!(
            kind_from_action("分红", false),
            ActionResult::Kind("dividend")
        );
        for text in ["入金", "Deposit", "Transfer In", "cash deposit"] {
            assert_eq!(
                kind_from_action(text, false),
                ActionResult::Kind("cash_deposit")
            );
        }
        for text in ["出金", "Withdraw", "transfer out", "cash withdrawal"] {
            assert_eq!(
                kind_from_action(text, false),
                ActionResult::Kind("cash_withdrawal")
            );
        }
        assert!(matches!(
            kind_from_action("Buy to Open", true),
            ActionResult::Unsupported(_)
        ));
        assert!(matches!(
            kind_from_action("whatever", false),
            ActionResult::Unknown(_)
        ));
    }

    #[test]
    fn normalize_row_supports_account_level_cash_transfers() {
        let mut mapping = mapping();
        mapping.fields.remove(&Field::Price);
        mapping.fields.insert(Field::Amount, 4);
        let cells = row(&["2026-01-02", "入金", "", "0", "10,000.50", "0", "", "", ""]);
        let parsed = normalize_row(1, 2, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Ok);
        let event = parsed.event.unwrap();
        assert_eq!(event.kind, "cash_deposit");
        assert_eq!(event.symbol, "");
        assert_eq!(event.qty, 0);
        assert_eq!(event.amount, 10_000.5);
        assert_eq!(event.price, 0.0);
        assert_eq!(event.fees, 0.0);
        assert!(event.expiry.is_none() && event.strike.is_none() && event.right.is_none());

        // A stray symbol is cleared with a warning instead of failing the row.
        let cells = row(&[
            "2026-01-03",
            "cash withdrawal",
            "AAPL",
            "0",
            "-250",
            "0",
            "",
            "",
            "",
        ]);
        let parsed = normalize_row(2, 3, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Warning);
        let event = parsed.event.unwrap();
        assert_eq!(event.kind, "cash_withdrawal");
        assert_eq!(event.symbol, "");
        assert_eq!(event.amount, 250.0);

        // A negative deposit is rejected so it cannot silently flip direction.
        let cells = row(&["2026-01-04", "Deposit", "", "0", "-100", "0", "", "", ""]);
        let parsed = normalize_row(3, 4, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Error);
        assert!(parsed
            .messages
            .iter()
            .any(|message| message.contains("不能为负数")));

        // Missing amount is an error.
        let cells = row(&["2026-01-05", "Deposit", "", "0", "", "0", "", "", ""]);
        let parsed = normalize_row(4, 5, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Error);
        assert!(parsed
            .messages
            .iter()
            .any(|message| message.contains("需要金额")));
    }

    #[test]
    fn cash_fingerprints_distinguish_same_day_amounts() {
        let candidate = |_id: &str, kind: &str, amount: f64| CandidateEvent {
            date: date!(2026 - 01 - 02).to_string(),
            kind: kind.to_string(),
            symbol: String::new(),
            qty: 0,
            price: 0.0,
            fees: 0.0,
            amount,
            expiry: None,
            strike: None,
            right: None,
            multiplier: 100,
            note: None,
        };
        let first = fingerprint_candidate(&candidate("a", "cash_deposit", 1_000.0), "main");
        let second = fingerprint_candidate(&candidate("b", "cash_deposit", 2_000.0), "main");
        assert_ne!(first, second);
        let withdrawal = fingerprint_candidate(&candidate("c", "cash_withdrawal", 1_000.0), "main");
        assert_ne!(first, withdrawal);
    }

    #[test]
    fn normalize_row_maps_option_open_with_fee_warning() {
        let cells = row(&[
            "2026-01-02",
            "Sell to Open",
            "aapl",
            "1",
            "2.00",
            "-1.00",
            "2026-02-20",
            "150",
            "P",
        ]);
        let row = normalize_row(1, 2, &cells, &mapping());
        assert_eq!(row.status, RowStatus::Warning);
        let event = row.event.unwrap();
        assert_eq!(event.kind, "option_open_short");
        assert_eq!(event.symbol, "AAPL");
        assert_eq!(event.fees, 1.0);
        assert_eq!(event.expiry.as_deref(), Some("2026-02-20"));
        assert_eq!(event.strike, Some(150.0));
        assert_eq!(event.right.as_deref(), Some("P"));
    }

    #[test]
    fn normalize_row_derives_option_price_from_amount() {
        let mut mapping = mapping();
        mapping.fields.remove(&Field::Price);
        mapping.fields.insert(Field::Amount, 4);
        let cells = row(&[
            "2026-01-02",
            "Sell to Open",
            "AAPL",
            "2",
            "400",
            "0",
            "2026-02-20",
            "150",
            "P",
        ]);
        let row = normalize_row(1, 2, &cells, &mapping);
        assert_eq!(row.status, RowStatus::Warning);
        assert_eq!(row.event.unwrap().price, 2.0);
    }

    #[test]
    fn normalize_row_rejects_incomplete_contract_and_long_options() {
        let cells = row(&[
            "2026-01-02",
            "Sell to Open",
            "AAPL",
            "1",
            "2.00",
            "0",
            "2026-02-20",
            "",
            "P",
        ]);
        let parsed = normalize_row(1, 2, &cells, &mapping());
        assert_eq!(parsed.status, RowStatus::Error);
        assert!(parsed.event.is_none());

        let cells = row(&[
            "2026-01-02",
            "Buy to Open",
            "AAPL",
            "1",
            "2.00",
            "0",
            "2026-02-20",
            "150",
            "P",
        ]);
        let parsed = normalize_row(1, 2, &cells, &mapping());
        assert_eq!(parsed.status, RowStatus::Error);
        assert!(parsed
            .messages
            .iter()
            .any(|message| message.contains("暂不支持")));
    }

    #[test]
    fn dividend_requires_shares_and_derives_per_share() {
        let mut mapping = mapping();
        mapping.fields.clear();
        mapping.fields.insert(Field::Date, 0);
        mapping.fields.insert(Field::Action, 1);
        mapping.fields.insert(Field::Symbol, 2);
        mapping.fields.insert(Field::Qty, 3);
        mapping.fields.insert(Field::Amount, 4);
        let cells = row(&["2026-01-02", "Dividend", "AAPL", "100", "50"]);
        let parsed = normalize_row(1, 2, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Warning);
        let event = parsed.event.unwrap();
        assert_eq!(event.kind, "dividend");
        assert_eq!(event.qty, 100);
        assert_eq!(event.price, 0.5);

        let cells = row(&["2026-01-02", "Dividend", "AAPL", "", "50"]);
        let parsed = normalize_row(2, 3, &cells, &mapping);
        assert_eq!(parsed.status, RowStatus::Error);
    }

    #[test]
    fn assignment_row_forces_zero_premium_and_keeps_fees() {
        let cells = row(&[
            "2026-02-20",
            "Assigned",
            "AAPL",
            "1",
            "3.00",
            "1.00",
            "2026-02-20",
            "150",
            "P",
        ]);
        let row = normalize_row(1, 2, &cells, &mapping());
        let event = row.event.unwrap();
        assert_eq!(event.kind, "option_assign");
        assert_eq!(event.price, 0.0);
        assert_eq!(event.fees, 1.0);
        assert!(row
            .messages
            .iter()
            .any(|message| message.contains("指派行不记权利金")));
    }

    #[test]
    fn fingerprints_normalize_float_noise_and_match_existing_event() {
        let candidate = CandidateEvent {
            date: "2026-01-02".to_string(),
            kind: "option_open_short".to_string(),
            symbol: "AAPL".to_string(),
            qty: 1,
            price: 2.000_000_1,
            fees: 1.0,
            amount: 0.0,
            expiry: Some("2026-02-20".to_string()),
            strike: Some(150.0),
            right: Some("P".to_string()),
            multiplier: 100,
            note: None,
        };
        let event = Event::sell_option(
            "main",
            "e1",
            1,
            date!(2026 - 01 - 02),
            contract(),
            1,
            2.0,
            1.0,
        );
        assert_eq!(
            fingerprint_candidate(&candidate, "main"),
            fingerprint_existing(&event)
        );
    }

    #[test]
    fn fingerprint_includes_amount_so_same_day_fees_are_distinct() {
        let fee = |amount: f64| CandidateEvent {
            date: "2026-01-02".to_string(),
            kind: "fee".to_string(),
            symbol: "AAPL".to_string(),
            qty: 0,
            price: 0.0,
            fees: 0.0,
            amount,
            expiry: None,
            strike: None,
            right: None,
            multiplier: 100,
            note: None,
        };
        let first = fee(2.0);
        let second = fee(3.0);
        assert_ne!(
            fingerprint_candidate(&first, "main"),
            fingerprint_candidate(&second, "main")
        );
        let event = Event::fee("main", "e1", 1, date!(2026 - 01 - 02), "AAPL", 2.0);
        assert_eq!(
            fingerprint_candidate(&first, "main"),
            fingerprint_existing(&event)
        );
    }

    #[test]
    fn preview_warns_when_same_day_close_precedes_open_order_matters() {
        let document = parse_document(
            "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
             2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n\
             2026-01-02,Buy to Close,AAPL,1,1.00,0,2026-02-20,150,P\n",
            None,
            None,
        )
        .unwrap();
        let (mapping, _) = auto_map(&document.headers);
        let preview = build_preview(&document, mapping, "detected", "main", &BTreeSet::new());
        assert!(preview
            .warnings
            .iter()
            .any(|warning| warning.contains("先平后开")));
    }

    #[test]
    fn preview_marks_duplicates_against_existing_and_within_file() {
        let document = parse_document(
            "日期,方向,代码,数量,价格,费用,到期日,行权价,看涨看跌\n\
             2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n\
             2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n\
             2026-01-03,Sell to Open,MSFT,1,3.00,0,2026-02-20,400,P\n",
            None,
            None,
        )
        .unwrap();
        let (mapping, _) = auto_map(&document.headers);
        let existing_event = Event::sell_option(
            "main",
            "e1",
            1,
            date!(2026 - 01 - 03),
            OptionContract::new("MSFT", date!(2026 - 02 - 20), 400.0, Right::Put),
            1,
            3.0,
            0.0,
        );
        let existing: BTreeSet<String> = [fingerprint_existing(&existing_event)]
            .into_iter()
            .collect();
        let preview = build_preview(&document, mapping, "detected", "main", &existing);
        assert_eq!(preview.counts.total, 3);
        assert_eq!(preview.counts.duplicate, 2);
        assert_eq!(preview.counts.selected, 1);
    }

    #[test]
    fn row_without_header_uses_generated_column_names() {
        let document = parse_document(
            "2026-01-02,Sell to Open,AAPL,1,2.00,0,2026-02-20,150,P\n",
            None,
            None,
        )
        .unwrap();
        assert!(!document.has_header);
        assert_eq!(document.headers.first().map(String::as_str), Some("列 1"));
    }

    #[test]
    fn mapping_validation_requires_date_symbol_and_kind() {
        let mut mapping = ColumnMapping::default();
        mapping.fields.insert(Field::Date, 0);
        assert!(validate_mapping(&mapping, 3).is_err());
        mapping.fields.insert(Field::Symbol, 1);
        assert!(validate_mapping(&mapping, 3).is_err());
        mapping.fields.insert(Field::Action, 2);
        assert!(validate_mapping(&mapping, 3).is_ok());
        assert!(validate_mapping(&mapping, 2).is_err());
    }

    #[test]
    fn broker_presets_map_vendor_specific_headers() {
        assert_eq!(presets().len(), 5);

        let ibkr = row(&[
            "Trade Date",
            "Transaction Type",
            "Symbol",
            "Description",
            "Quantity",
            "T. Price",
            "Comm/Fee",
            "Amount",
        ]);
        let (mapping, warnings) = auto_map_with_preset(&ibkr, Some("ibkr"));
        assert_eq!(mapping.fields.get(&Field::Date), Some(&0));
        assert_eq!(mapping.fields.get(&Field::Action), Some(&1));
        assert_eq!(mapping.fields.get(&Field::Symbol), Some(&2));
        assert_eq!(mapping.fields.get(&Field::OptionSymbol), Some(&3));
        assert_eq!(mapping.fields.get(&Field::Fees), Some(&6));
        assert!(warnings.iter().any(|warning| warning.contains("盈透")));

        let futu = row(&[
            "成交时间",
            "证券代码",
            "名称",
            "方向",
            "成交数量",
            "成交价格",
            "总金额",
            "交易费用",
        ]);
        let (mapping, _) = auto_map_with_preset(&futu, Some("futu"));
        assert_eq!(mapping.fields.get(&Field::Note), Some(&2));
        assert_eq!(mapping.fields.get(&Field::Fees), Some(&7));

        let firstrade = row(&[
            "日期",
            "交易类别",
            "数量",
            "说明",
            "代号",
            "账户类别",
            "价格",
            "金额",
        ]);
        let (mapping, warnings) = auto_map_with_preset(&firstrade, Some("firstrade"));
        assert_eq!(mapping.fields.get(&Field::Date), Some(&0));
        assert_eq!(mapping.fields.get(&Field::Action), Some(&1));
        assert_eq!(mapping.fields.get(&Field::Qty), Some(&2));
        assert_eq!(mapping.fields.get(&Field::Note), Some(&3));
        assert_eq!(mapping.fields.get(&Field::Symbol), Some(&4));
        assert_eq!(mapping.fields.get(&Field::Price), Some(&6));
        assert_eq!(mapping.fields.get(&Field::Amount), Some(&7));
        assert!(warnings.iter().any(|warning| warning.contains("第一证券")));

        let schwab = row(&[
            "Date",
            "Action",
            "Symbol",
            "Description",
            "Quantity",
            "Price",
            "Fees & Comm",
            "Amount",
        ]);
        let (mapping, warnings) = auto_map_with_preset(&schwab, Some("schwab"));
        assert_eq!(mapping.fields.get(&Field::Date), Some(&0));
        assert_eq!(mapping.fields.get(&Field::Action), Some(&1));
        assert_eq!(mapping.fields.get(&Field::Symbol), Some(&2));
        assert_eq!(mapping.fields.get(&Field::Note), Some(&3));
        assert_eq!(mapping.fields.get(&Field::OptionSymbol), None);
        assert_eq!(mapping.fields.get(&Field::Qty), Some(&4));
        assert_eq!(mapping.fields.get(&Field::Price), Some(&5));
        assert_eq!(mapping.fields.get(&Field::Fees), Some(&6));
        assert_eq!(mapping.fields.get(&Field::Amount), Some(&7));
        assert_eq!(mapping.date_format, DateFormat::MonthDayYear);
        assert!(warnings.iter().any(|warning| warning.contains("嘉信")));
        assert!(presets().iter().any(|preset| preset.id == "firstrade"));

        let (_, warnings) = auto_map_with_preset(&ibkr, Some("unknown"));
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("未知的券商预设")));
    }

    const FIRSTRADE_CN: &str = "日期,交易类别,数量,说明,代号,账户类别,价格,金额\n\
2026-11-20,卖出,-1,CALL TEST 05/21/27 55 OPEN,TEST270521C00055000,融资,1.7,169.97\n\
2026-11-20,买进,1,CALL TEST 12/04/26 50 CLOSING,TEST261204C00050000,融资,0.04,-4.02\n\
2026-11-06,卖出,-1,CALL TEST 12/04/26 50 OPEN,TEST261204C00050000,融资,0.57,56.97\n\
2026-11-05,买进,100,TEST ETF 1 ASSIGNED,TEST,融资,55,\"-5,500.00\"\n\
2026-10-02,买进,1,PUT TEST 10/30/26 45 CLOSING,TEST261030P00045000,融资,0.13,-13.02\n\
2026-10-02,卖出,-1,PUT TEST 11/20/26 55 OPEN,TEST261120P00055000,融资,1.98,197.97\n\
2026-09-17,买进,1,PUT TEST 11/20/26 45 CLOSING,TEST261120P00045000,融资,1.2,-120.02\n\
2026-09-15,买进,1,PUT TEST 10/09/26 50 CLOSING,TEST261009P00050000,融资,1.27,-127.02\n\
2026-09-15,买进,1,PUT TEST 10/02/26 46 CLOSING,TEST261002P00046000,融资,0.37,-37.02\n\
2026-09-15,卖出,-1,PUT TEST 10/30/26 45 OPEN,TEST261030P00045000,融资,1,99.97\n\
2026-09-15,卖出,-1,PUT TEST 11/20/26 45 OPEN,TEST261120P00045000,融资,1.58,157.97\n\
2026-09-09,卖出,-1,PUT TEST 10/09/26 50 OPEN,TEST261009P00050000,融资,0.9,89.97\n\
2026-09-01,卖出,-1,PUT TEST 10/02/26 46 OPEN,TEST261002P00046000,融资,0.55,54.97\n";

    fn preview_row(preview: &ImportPreview, row_number: u32) -> &CandidateRow {
        preview
            .rows
            .iter()
            .find(|row| row.row_number == row_number)
            .unwrap()
    }

    #[test]
    fn firstrade_chinese_headers_map_with_and_without_preset() {
        let document = parse_document(FIRSTRADE_CN, None, None).unwrap();
        assert!(document.has_header);
        let (mapping, _) = auto_map(&document.headers);
        assert_eq!(mapping.fields.get(&Field::Date), Some(&0));
        assert_eq!(mapping.fields.get(&Field::Action), Some(&1));
        assert_eq!(mapping.fields.get(&Field::Qty), Some(&2));
        assert_eq!(mapping.fields.get(&Field::Note), Some(&3));
        assert_eq!(mapping.fields.get(&Field::Symbol), Some(&4));
        assert_eq!(mapping.fields.get(&Field::Price), Some(&6));
        assert_eq!(mapping.fields.get(&Field::Amount), Some(&7));
        assert!(validate_mapping(&mapping, document.headers.len()).is_ok());
    }

    #[test]
    fn firstrade_rows_infer_option_kinds_and_fees() {
        let document = parse_document(FIRSTRADE_CN, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("firstrade"));
        let preview = build_preview(&document, mapping, "preset", "main", &BTreeSet::new());
        assert_eq!(preview.counts.total, 13);
        assert_eq!(preview.counts.error, 0);

        let open = preview_row(&preview, 1).event.clone().unwrap();
        assert_eq!(open.kind, "option_open_short");
        assert_eq!(open.symbol, "TEST");
        assert_eq!(open.qty, 1);
        assert_eq!(open.price, 1.7);
        assert!((open.fees - 0.03).abs() < 1e-9);
        assert_eq!(open.expiry.as_deref(), Some("2027-05-21"));
        assert_eq!(open.strike, Some(55.0));
        assert_eq!(open.right.as_deref(), Some("C"));
        // Signed quantities from a sell row should not raise warnings.
        assert!(!preview_row(&preview, 1)
            .messages
            .iter()
            .any(|message| message.contains("数量为负")));

        let close = preview_row(&preview, 2).event.clone().unwrap();
        assert_eq!(close.kind, "option_close");
        assert_eq!(close.expiry.as_deref(), Some("2026-12-04"));
        assert_eq!(close.strike, Some(50.0));
        assert!((close.fees - 0.02).abs() < 1e-9);
    }

    #[test]
    fn firstrade_assigned_stock_row_becomes_an_assignment() {
        let document = parse_document(FIRSTRADE_CN, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("firstrade"));
        let preview = build_preview(&document, mapping, "preset", "main", &BTreeSet::new());
        let row = preview_row(&preview, 4);
        assert_eq!(row.status, RowStatus::Ok);
        let event = row.event.clone().unwrap();
        assert_eq!(event.kind, "option_assign");
        assert_eq!(event.qty, 1);
        assert_eq!(event.price, 0.0);
        assert_eq!(event.amount, 0.0);
        assert_eq!(event.fees, 0.0);
        assert_eq!(event.expiry.as_deref(), Some("2026-11-20"));
        assert_eq!(event.strike, Some(55.0));
        assert_eq!(event.right.as_deref(), Some("P"));
        assert!(row
            .messages
            .iter()
            .any(|message| message.contains("已匹配未平仓合约")));
    }

    #[test]
    fn assigned_row_without_open_contract_is_flagged() {
        let text = "日期,交易类别,数量,说明,代号,账户类别,价格,金额\n\
            2026-11-05,买进,100,TEST ETF 1 ASSIGNED,TEST,融资,55,\"-5,500.00\"\n";
        let document = parse_document(text, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("firstrade"));
        let preview = build_preview(&document, mapping, "preset", "main", &BTreeSet::new());
        let row = &preview.rows[0];
        assert_eq!(row.status, RowStatus::Error);
        assert!(row
            .messages
            .iter()
            .any(|message| message.contains("未找到可匹配的未平仓")));
    }

    #[test]
    fn explicit_assignment_row_keeps_the_share_row_out() {
        let text = "日期,交易类别,数量,说明,代号,账户类别,价格,金额\n\
            2026-01-02,卖出,-1,PUT TEST 02/20/26 55 OPEN,TEST260220P00055000,融资,1.5,149.97\n\
            2026-02-20,买进,1,PUT TEST 02/20/26 55 ASSIGNED,TEST260220P00055000,融资,0,0\n\
            2026-02-20,买进,100,TEST ETF 1 ASSIGNED,TEST,融资,55,\"-5,500.00\"\n";
        let document = parse_document(text, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("firstrade"));
        let preview = build_preview(&document, mapping, "preset", "main", &BTreeSet::new());
        assert_eq!(preview.counts.error, 0);

        let assignment = preview.rows[1].event.clone().unwrap();
        assert_eq!(assignment.kind, "option_assign");
        assert_eq!(assignment.qty, 1);
        assert_eq!(assignment.strike, Some(55.0));

        let shares = &preview.rows[2];
        assert_eq!(shares.status, RowStatus::Duplicate);
        assert!(!shares.selected_by_default);
        assert!(shares
            .messages
            .iter()
            .any(|message| message.contains("已有同日的期权指派记录")));
    }

    #[test]
    fn plain_buy_sell_actions_follow_contract_presence() {
        assert_eq!(
            kind_from_action("买入", true),
            ActionResult::Kind("option_close")
        );
        assert_eq!(
            kind_from_action("卖出", true),
            ActionResult::Kind("option_open_short")
        );
        assert_eq!(
            kind_from_action("买进", false),
            ActionResult::Kind("shares_buy")
        );
        assert_eq!(
            kind_from_action("卖出", false),
            ActionResult::Kind("shares_sell")
        );
    }

    const SCHWAB_CSV: &str = r#""Date","Action","Symbol","Description","Quantity","Price","Fees & Comm","Amount"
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

    fn schwab_preview(text: &str) -> ImportPreview {
        let document = parse_document(text, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("schwab"));
        build_preview_with_positions(
            &document,
            mapping,
            "preset",
            "main",
            &BTreeSet::new(),
            &[],
            BrokerFormat::from_preset(Some("schwab")),
        )
    }

    #[test]
    fn schwab_display_option_symbol_and_as_of_dates_parse() {
        let parsed = parse_schwab_option_symbol("SOXL 12/24/2026 25.00 P").unwrap();
        assert_eq!(parsed.underlying, "SOXL");
        assert_eq!(parsed.expiry, "2026-12-24");
        assert_eq!(parsed.strike, 25.0);
        assert_eq!(parsed.right, "P");
        let call = parse_schwab_option_symbol("SOXL 01/21/2028 120 CALL").unwrap();
        assert_eq!(call.right, "C");
        assert!(parse_schwab_option_symbol("SOXL").is_none());
        assert!(parse_schwab_option_symbol("SOXL 12/24/2026 25.00 X").is_none());
        assert_eq!(
            parse_occ_symbol("TEST261204C00050000").unwrap().strike,
            50.0
        );
        assert_eq!(
            schwab_effective_date("11/23/2026 as of 11/20/2026"),
            "11/20/2026"
        );
        assert_eq!(schwab_effective_date("12/17/2026"), "12/17/2026");
        assert_eq!(
            BrokerFormat::from_preset(Some("schwab")),
            BrokerFormat::Schwab
        );
        assert_eq!(
            BrokerFormat::from_preset(Some("firstrade")),
            BrokerFormat::Generic
        );
        assert_eq!(BrokerFormat::from_preset(None), BrokerFormat::Generic);
    }

    #[test]
    fn schwab_statement_preview_splits_assignments_from_share_rows() {
        let preview = schwab_preview(SCHWAB_CSV);
        assert_eq!(preview.counts.total, 14);
        assert_eq!(preview.counts.error, 0);
        assert_eq!(preview.counts.warning, 0);
        assert_eq!(preview.counts.ok, 12);
        assert_eq!(preview.counts.duplicate, 2);
        assert_eq!(preview.counts.selected, 12);

        let close = preview_row(&preview, 1);
        assert_eq!(close.status, RowStatus::Ok);
        let close_event = close.event.clone().unwrap();
        assert_eq!(close_event.date, "2026-12-17");
        assert_eq!(close_event.kind, "option_close");
        assert_eq!(close_event.symbol, "SOXL");
        assert_eq!(close_event.expiry.as_deref(), Some("2026-12-24"));
        assert_eq!(close_event.strike, Some(25.0));
        assert_eq!(close_event.right.as_deref(), Some("P"));
        assert_eq!(close_event.qty, 1);
        assert!((close_event.price - 0.26).abs() < 1e-9);
        assert!((close_event.fees - 0.66).abs() < 1e-9);
        assert!((close_event.amount + 26.66).abs() < 1e-9);
        assert_eq!(
            close_event.note.as_deref(),
            Some("PUT DRXN SEMICN BULL 3X $25 EXP 12/24/26")
        );

        let open_call = preview_row(&preview, 4).event.clone().unwrap();
        assert_eq!(open_call.kind, "option_open_short");
        assert_eq!(open_call.expiry.as_deref(), Some("2028-01-21"));
        assert_eq!(open_call.strike, Some(120.0));
        assert_eq!(open_call.right.as_deref(), Some("C"));
        assert!((open_call.fees - 0.68).abs() < 1e-9);

        let assigned_put = preview_row(&preview, 5).event.clone().unwrap();
        assert_eq!(assigned_put.date, "2026-11-20");
        assert_eq!(assigned_put.kind, "option_assign");
        assert_eq!(assigned_put.expiry.as_deref(), Some("2026-11-20"));
        assert_eq!(assigned_put.strike, Some(60.0));
        assert_eq!(assigned_put.right.as_deref(), Some("P"));
        assert_eq!(assigned_put.qty, 1);
        assert_eq!(assigned_put.price, 0.0);
        assert_eq!(assigned_put.amount, 0.0);

        let paired_buy = preview_row(&preview, 6);
        assert_eq!(paired_buy.status, RowStatus::Duplicate);
        assert!(!paired_buy.selected_by_default);
        assert!(paired_buy
            .messages
            .iter()
            .any(|message| message.contains("已有同日的期权指派记录")));
        let paired_event = paired_buy.event.clone().unwrap();
        assert_eq!(paired_event.kind, "shares_buy");
        assert_eq!(paired_event.symbol, "SOXL");
        assert_eq!(paired_event.qty, 100);
        assert!((paired_event.price - 60.0).abs() < 1e-9);

        let later_assignment = preview_row(&preview, 9).event.clone().unwrap();
        assert_eq!(later_assignment.date, "2026-11-19");
        assert_eq!(later_assignment.kind, "option_assign");
        assert_eq!(later_assignment.expiry.as_deref(), Some("2026-11-20"));
        assert_eq!(later_assignment.strike, Some(75.0));

        let second_buy = preview_row(&preview, 10);
        assert_eq!(second_buy.status, RowStatus::Duplicate);
        assert!(!second_buy.selected_by_default);
        assert!(second_buy
            .messages
            .iter()
            .any(|message| message.contains("已有同日的期权指派记录")));

        let put_open = preview_row(&preview, 11).event.clone().unwrap();
        assert_eq!(put_open.kind, "option_open_short");
        assert_eq!(put_open.expiry.as_deref(), Some("2026-11-20"));
        assert_eq!(put_open.strike, Some(60.0));
        assert!((put_open.price - 1.8).abs() < 1e-9);
    }

    #[test]
    fn schwab_symbols_require_the_schwab_broker_selection() {
        let document = parse_document(SCHWAB_CSV, None, None).unwrap();
        let (mapping, _) = auto_map_with_preset(&document.headers, Some("schwab"));
        let preview = build_preview_with_positions(
            &document,
            mapping,
            "preset",
            "main",
            &BTreeSet::new(),
            &[],
            BrokerFormat::Generic,
        );
        assert_eq!(preview_row(&preview, 1).status, RowStatus::Error);
        assert!(preview.counts.error > 0);
    }
}
