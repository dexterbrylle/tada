use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Vendor {
    Claude,
    Codex,
    Antigravity,
    DeepSeek,
}

impl Vendor {
    pub const ALL: [Vendor; 4] = [Self::Claude, Self::Codex, Self::Antigravity, Self::DeepSeek];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::DeepSeek => "DeepSeek",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    FiveHour,
    Week,
    Other(String),
}

impl Label {
    pub fn text(&self) -> &str {
        match self {
            Self::FiveHour => "5-hour",
            Self::Week => "Week",
            Self::Other(text) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reset {
    At(i64),
    Text(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub label: Label,
    pub left_pct: u8,
    pub resets: Reset,
    pub in_icon: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pool {
    pub name: Option<String>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetCredit {
    pub count: u32,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quota {
    Pools {
        pools: Vec<Pool>,
        reset_credit: Option<ResetCredit>,
    },
    Balance {
        cents: u32,
        available: bool,
    },
    NoPlanLimits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub quota: Quota,
    pub read_at: SystemTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    Failed(String),
    Notice(String),
    NotFree(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub vendor: Vendor,
    pub last_good: Option<Reading>,
    pub error: Option<ProbeError>,
}

pub fn pool_value(_pool: &Pool) -> Option<u8> {
    todo!()
}

pub fn vendor_value(_quota: &Quota) -> Option<u8> {
    todo!()
}

pub fn is_low_pct(_pct: u8) -> bool {
    todo!()
}

pub fn is_low_balance(_cents: u32, _available: bool) -> bool {
    todo!()
}

pub fn is_stale(_read_at: SystemTime, _now: SystemTime) -> bool {
    todo!()
}

pub fn left_from_fraction(_f: f64) -> Option<u8> {
    todo!()
}

pub fn left_from_used(_used: f64) -> Option<u8> {
    todo!()
}

pub fn balance_text(_cents: u32) -> String {
    todo!()
}

pub fn accessibility_label(_rows: &[Row], _now: SystemTime) -> String {
    todo!()
}

pub fn error_line(_row: &Row) -> Option<String> {
    todo!()
}
