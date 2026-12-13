use crate::model::{Reset, ResetCredit};

pub fn parse_rfc3339(_s: &str) -> Option<i64> {
    todo!()
}

pub fn parse_claude_when(_s: &str, _now: i64) -> Option<i64> {
    todo!()
}

pub fn reset_text(_reset: &Reset, _now: i64) -> String {
    todo!()
}

pub fn reset_tooltip(_reset: &Reset) -> Option<String> {
    todo!()
}

pub fn hhmm(_t: i64) -> String {
    todo!()
}

pub fn day_month(_t: i64) -> String {
    todo!()
}

pub fn credit_text(_c: &ResetCredit) -> String {
    todo!()
}
