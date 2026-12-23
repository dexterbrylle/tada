//! The credit rules of the contract, the captions they produce and the
//! accessibility label.
mod common;

use ai_quota::model::*;
use ai_quota::timefmt::gauge_caption;
use common::*;

const NOW: i64 = 1_797_170_400;

/// 12-hour clock text of the local time at `t`, from the local 24-hour clock.
fn clock12(t: i64) -> String {
    let l = local(t);
    let (h, m) = l.hhmm.split_once(':').unwrap();
    let h: u32 = h.parse().unwrap();
    format!(
        "{}:{m}{}",
        (h + 11) % 12 + 1,
        if h < 12 { "am" } else { "pm" }
    )
}

fn c(remaining_cents: u32, limit_cents: Option<u32>, available: bool, kind: CreditKind) -> Credits {
    Credits {
        remaining_cents,
        limit_cents,
        currency: Currency::Usd,
        available,
        resets: Reset::Unknown,
        kind,
    }
}

fn capped(remaining_cents: u32, limit_cents: u32) -> Credits {
    c(
        remaining_cents,
        Some(limit_cents),
        true,
        CreditKind::UsageCredits,
    )
}

#[test]
fn credits_pct_is_none_without_a_limit() {
    assert_eq!(credits_pct(&Credits::prepaid_usd(1234, true)), None);
    assert_eq!(credits_pct(&c(0, None, true, CreditKind::Prepaid)), None);
    assert_eq!(
        credits_pct(&c(u32::MAX, None, true, CreditKind::ApiCredits)),
        None
    );
}

#[test]
fn credits_pct_is_remaining_over_limit_rounded_into_1_to_100() {
    for (remaining, limit, want) in [
        (0, 5000, 0),
        (1, 5000, 1),
        (5000, 5000, 100),
        (5001, 5000, 100),
        (2500, 5000, 50),
        (3150, 5000, 63),
        (100, 800, 13),
        (12, 100, 12),
        (1, 200, 1), // 0.5% rounds up, then the floor keeps it at 1
        (3, 200, 2), // 1.5%
        (1, 3, 33),
        (2, 3, 67),
        (5, 0, 100), // a zero limit with something left
        (0, 0, 0),
        (u32::MAX, u32::MAX, 100),
        (u32::MAX, 1, 100),
        (1, u32::MAX, 1),
    ] {
        assert_eq!(
            credits_pct(&capped(remaining, limit)),
            Some(want),
            "{remaining} of {limit}"
        );
    }
}

#[test]
fn a_capped_credit_with_nothing_left_is_used_up_but_not_low() {
    assert!(!is_low_credits(&capped(0, 5000)));
    assert!(is_low_credits(&c(
        0,
        Some(5000),
        false,
        CreditKind::Prepaid
    )));
    // Uncapped at zero is still something to act on.
    assert!(is_low_credits(&Credits::prepaid_usd(0, true)));
}

#[test]
fn ninety_nine_cents_is_low_and_a_hundred_is_not() {
    for (cents, want) in [
        (99, true),
        (100, false),
        (1, true),
        (0, true),
        (u32::MAX, false),
    ] {
        assert_eq!(
            is_low_credits(&Credits::prepaid_usd(cents, true)),
            want,
            "{cents}"
        );
        assert_eq!(
            is_low_credits(&c(cents, None, true, CreditKind::ApiCredits)),
            want,
            "{cents} api"
        );
    }
    // With a matching limit the percentage decides too, and it agrees.
    assert!(is_low_credits(&capped(99, 100)));
    assert!(!is_low_credits(&capped(100, 100)));
    // A limit so large that a dollar rounds to 1% is low by the percentage rule.
    assert!(is_low_credits(&capped(100, u32::MAX)));
    assert!(!is_low_credits(&capped(u32::MAX, u32::MAX)));
}

#[test]
fn fourteen_percent_is_low_and_fifteen_is_not() {
    for (remaining, limit, want) in [
        (1400, 10000, true),
        (1500, 10000, false),
        (140, 1000, true),
        (150, 1000, false),
        (14, 100, true),
        (15, 100, true),        // fifteen cents is also under a dollar
        (100, 1_000_000, true), // rounded to 1%, not excused by the cents
        (100, 100, false),
    ] {
        assert_eq!(
            is_low_credits(&capped(remaining, limit)),
            want,
            "{remaining} of {limit}"
        );
    }
}

#[test]
fn an_unavailable_credit_is_low_whatever_else_is_true() {
    assert!(is_low_credits(&c(
        5000,
        Some(5000),
        false,
        CreditKind::UsageCredits
    )));
    assert!(is_low_credits(&c(
        0,
        Some(5000),
        false,
        CreditKind::UsageCredits
    )));
    assert!(is_low_credits(&c(
        u32::MAX,
        None,
        false,
        CreditKind::Prepaid
    )));
}

#[test]
fn money_text_keeps_two_decimals() {
    for (cents, want) in [
        (0, "$0.00"),
        (5, "$0.05"),
        (50, "$0.50"),
        (99, "$0.99"),
        (100, "$1.00"),
        (301, "$3.01"),
        (3150, "$31.50"),
        (12300, "$123.00"),
        (u32::MAX, "$42949672.95"),
    ] {
        assert_eq!(money_text(cents, Currency::Usd), want, "{cents}");
    }
    assert_eq!(money_text(301, Currency::Cny), "¥3.01");
    assert_eq!(money_text(0, Currency::Cny), "¥0.00");
}

#[test]
fn credits_note_names_the_kind_and_the_limit() {
    for kind in [
        CreditKind::Prepaid,
        CreditKind::ApiCredits,
        CreditKind::UsageCredits,
    ] {
        let lead = match kind {
            CreditKind::Prepaid => "Prepaid",
            CreditKind::ApiCredits => "API credits",
            CreditKind::UsageCredits => "Usage credits",
        };
        let unused = c(1420, None, true, kind);
        assert_eq!(credits_note(&unused), format!("{lead}: $14.20 left"));
        let limited = c(1420, Some(5000), true, kind);
        assert_eq!(
            credits_note(&limited),
            format!("{lead}: $14.20 / $50.00 left")
        );
    }
    let cny = c(1420, Some(5000), true, CreditKind::UsageCredits);
    let cny = Credits {
        currency: Currency::Cny,
        ..cny
    };
    assert_eq!(credits_note(&cny), "Usage credits: ¥14.20 / ¥50.00 left");
    assert_eq!(
        credits_note(&Credits::prepaid_usd(0, true)),
        "Prepaid: $0.00 left"
    );
}

fn row_with(vendor: Vendor, credits: Credits) -> Row {
    row(vendor, Quota::Credits(credits), NOW)
}

#[test]
fn a_caption_is_the_reset_when_there_is_one() {
    let at_reset = |seconds| Reset::At(NOW + seconds);
    for kind in [
        CreditKind::Prepaid,
        CreditKind::ApiCredits,
        CreditKind::UsageCredits,
    ] {
        let mut credits = c(1420, None, true, kind);
        credits.resets = at_reset(2 * 3600 + 51 * 60);
        assert_eq!(
            gauge_caption(&row_with(Vendor::Moonshot, credits), NOW),
            clock12(NOW + 2 * 3600 + 51 * 60)
        );
    }
    let mut credits = c(3150, Some(5000), true, CreditKind::UsageCredits);
    credits.resets = Reset::Text("in a while".into());
    assert_eq!(
        gauge_caption(&row_with(Vendor::OpenCode, credits), NOW),
        "in a while"
    );
    let mut credits = c(3150, Some(5000), true, CreditKind::UsageCredits);
    credits.resets = Reset::At(NOW + 3 * 86400);
    let l = local(NOW + 3 * 86400);
    assert_eq!(
        gauge_caption(&row_with(Vendor::OpenCode, credits), NOW),
        format!("{} {} {}", l.weekday, l.day, l.month)
    );
}

#[test]
fn a_caption_without_a_reset_is_the_kind() {
    for (kind, want) in [
        (CreditKind::Prepaid, "Prepaid"),
        (CreditKind::ApiCredits, "API credits"),
        (CreditKind::UsageCredits, "Credits"),
    ] {
        for limit in [None, Some(5000)] {
            let credits = c(1420, limit, true, kind);
            assert_eq!(
                gauge_caption(&row_with(Vendor::Omp, credits), NOW),
                want,
                "{kind:?} {limit:?}"
            );
        }
    }
}

#[test]
fn a_failed_row_reads_read_failed_and_an_unread_one_is_empty() {
    let mut failed = row_with(Vendor::OpenCode, capped(3150, 5000));
    failed.error = Some(ProbeError::Failed("boom".into()));
    assert_eq!(gauge_caption(&failed, NOW), "Read failed");
    let mut failed_unread = unread(Vendor::Moonshot);
    failed_unread.error = Some(ProbeError::Failed("boom".into()));
    assert_eq!(gauge_caption(&failed_unread, NOW), "Read failed");
    assert_eq!(gauge_caption(&unread(Vendor::Moonshot), NOW), "");
}

#[test]
fn accessibility_reads_every_one_of_the_eight_vendors() {
    use Vendor::*;
    let mut unavailable = capped(400, 5000);
    unavailable.available = false;
    let rows = [
        row(Claude, percent(97), NOW),
        row(Codex, percent(98), NOW),
        row(Antigravity, percent(95), NOW),
        row_with(OpenCode, capped(3150, 5000)),
        row_with(Omp, c(1200, None, true, CreditKind::UsageCredits)),
        row_with(Kimi, unavailable),
        row(DeepSeek, balance(301, true), NOW),
        unread(Moonshot),
    ];
    assert_eq!(
        accessibility_label(&rows, at(NOW)),
        "Claude 97% left, Codex 98% left, Antigravity 95% left, \
         OpenCode $31.50 of $50.00 left, OMP $12.00 left, \
         Kimi $4.00 of $50.00 left, unavailable, DeepSeek $3.01 left, \
         Moonshot not read yet"
    );
}

#[test]
fn accessibility_uses_the_row_currency_and_the_unavailable_note() {
    let cny = Credits {
        remaining_cents: 301,
        currency: Currency::Cny,
        ..Credits::prepaid_usd(0, true)
    };
    assert_eq!(
        accessibility_label(&[row_with(Vendor::Moonshot, cny)], at(NOW)),
        "Moonshot ¥3.01 left"
    );
    let unavailable = Credits::prepaid_usd(301, false);
    assert_eq!(
        accessibility_label(&[row_with(Vendor::DeepSeek, unavailable)], at(NOW)),
        "DeepSeek $3.01 left, unavailable"
    );
}
