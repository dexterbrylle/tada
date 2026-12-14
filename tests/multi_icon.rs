//! The 4-slot menu bar icon for five or more vendors.
mod common;

use ai_quota::icon::{layout, slots, Slot, Slot::*};
use ai_quota::model::*;
use common::*;

const NOW: i64 = 1_797_170_400;

fn of(rows: &[Row]) -> Vec<Slot> {
    slots(rows, at(NOW))
}

fn plan_row(vendor: Vendor, pct: u8) -> Row {
    row(vendor, percent(pct), NOW)
}

fn credit_row(vendor: Vendor, credits: Credits) -> Row {
    row(vendor, Quota::Credits(credits), NOW)
}

fn capped(remaining: u32, limit: u32) -> Credits {
    Credits {
        remaining_cents: remaining,
        limit_cents: Some(limit),
        currency: Currency::Usd,
        available: true,
        resets: Reset::Unknown,
        kind: CreditKind::UsageCredits,
    }
}

fn uncapped(cents: u32) -> Credits {
    Credits::prepaid_usd(cents, true)
}

/// The first `n` vendors, every one a plan bar at 50%.
fn all_plans(n: usize) -> Vec<Row> {
    Vendor::ALL[..n].iter().map(|v| plan_row(*v, 50)).collect()
}

#[test]
fn one_to_four_vendors_keep_one_slot_each() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 97),
        plan_row(Codex, 0),
        plan_row(Antigravity, 50),
        credit_row(DeepSeek, uncapped(301)),
    ];
    assert_eq!(of(&rows[..1]), [Bar(97)]);
    assert_eq!(of(&rows[..2]), [Bar(97), Bar(0)]);
    assert_eq!(of(&rows[..3]), [Bar(97), Bar(0), Bar(50)]);
    assert_eq!(of(&rows), [Bar(97), Bar(0), Bar(50), Dot]);
}

#[test]
fn a_capped_credit_is_a_bar_at_its_percentage_with_four_vendors() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        credit_row(OpenCode, capped(3150, 5000)),
        credit_row(DeepSeek, uncapped(301)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(63), Dot]);
}

#[test]
fn five_vendors_with_a_healthy_credit_are_three_bars_and_a_dot() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        plan_row(OpenCode, 60),
        credit_row(DeepSeek, uncapped(1200)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Dot]);
}

#[test]
fn five_to_eight_plan_vendors_show_the_lowest_bar_of_the_overflow() {
    let pcts = [80u8, 90, 70, 60, 50, 40, 30, 20];
    for n in 5..=8 {
        let rows: Vec<Row> = Vendor::ALL[..n]
            .iter()
            .zip(pcts)
            .map(|(v, pct)| plan_row(*v, pct))
            .collect();
        let overflow = *pcts[3..n].iter().min().unwrap();
        assert_eq!(
            of(&rows),
            [Bar(80), Bar(90), Bar(70), Bar(overflow)],
            "{n} vendors"
        );
    }
}

#[test]
fn plan_vendors_with_nothing_fresh_show_a_stub() {
    let pcts = [80u8, 90, 70, 60, 50, 40];
    for n in 5..=6 {
        let rows: Vec<Row> = Vendor::ALL[..n]
            .iter()
            .zip(pcts)
            .map(|(v, pct)| row(*v, percent(pct), NOW - 3601))
            .collect();
        assert_eq!(of(&rows), [Stub, Stub, Stub, Stub], "{n} stale vendors");
        let unread: Vec<Row> = Vendor::ALL[..n].iter().map(|v| unread(*v)).collect();
        assert_eq!(of(&unread), [Stub, Stub, Stub, Stub], "{n} unread vendors");
    }
}

#[test]
fn one_low_credit_among_healthy_ones_is_a_ring() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        plan_row(OpenCode, 60),
        credit_row(DeepSeek, uncapped(1200)),
        credit_row(Moonshot, uncapped(99)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Ring]);
}

#[test]
fn a_used_up_capped_credit_is_a_ring() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        credit_row(OpenCode, capped(0, 5000)),
        plan_row(Kimi, 50),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Ring]);
}

#[test]
fn credits_that_are_all_stale_or_unread_are_a_stub() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        row(DeepSeek, Quota::Credits(uncapped(1200)), NOW - 3601),
        unread(Moonshot),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Stub]);
    // A capped reading that went stale counts the same way.
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        row(OpenCode, Quota::Credits(capped(3150, 5000)), NOW - 3601),
        unread(DeepSeek),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Stub]);
}

#[test]
fn a_stale_low_credit_beside_a_fresh_healthy_one_is_a_dot() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        plan_row(Antigravity, 70),
        row(DeepSeek, Quota::Credits(uncapped(50)), NOW - 3601),
        credit_row(Moonshot, uncapped(1200)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(70), Dot]);
}

#[test]
fn unread_prepaid_vendors_at_launch_are_a_stub() {
    use Vendor::*;
    let rows = [
        unread(Claude),
        unread(Codex),
        unread(Antigravity),
        unread(OpenCode),
        unread(DeepSeek),
        unread(Moonshot),
    ];
    assert_eq!(of(&rows), [Stub, Stub, Stub, Stub]);
}

#[test]
fn a_capped_credit_vendor_can_be_one_of_the_first_three_bars() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        credit_row(OpenCode, capped(3150, 5000)),
        credit_row(DeepSeek, uncapped(1200)),
        credit_row(Moonshot, uncapped(1300)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Bar(63), Dot]);
}

#[test]
fn fewer_than_three_bars_shows_what_there_is_plus_one() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        credit_row(OpenCode, uncapped(500)),
        credit_row(DeepSeek, uncapped(1200)),
        credit_row(Moonshot, uncapped(1300)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(90), Dot]);
}

#[test]
fn vendors_without_plan_limits_do_not_count_towards_five() {
    use Vendor::*;
    let rows = [
        plan_row(Claude, 80),
        plan_row(Codex, 90),
        row(Antigravity, Quota::NoPlanLimits, NOW),
        credit_row(DeepSeek, uncapped(1200)),
        credit_row(Moonshot, uncapped(1300)),
    ];
    // Four visible vendors: the unchanged one-slot-each rule.
    assert_eq!(of(&rows), [Bar(80), Bar(90), Dot, Dot]);
    let rows = [
        plan_row(Claude, 80),
        row(Codex, Quota::NoPlanLimits, NOW),
        plan_row(Antigravity, 70),
        row(OpenCode, Quota::NoPlanLimits, NOW),
        credit_row(DeepSeek, uncapped(1200)),
    ];
    assert_eq!(of(&rows), [Bar(80), Bar(70), Dot]);
}

/// Every mix of readings the strip can hold: five to eight visible vendors,
/// over fresh, stale and unread rows and both kinds of credit.
fn mixes() -> Vec<Vec<Row>> {
    let mut out = Vec::new();
    for n in 5..=8 {
        out.push(all_plans(n));
        out.push(
            Vendor::ALL[..n]
                .iter()
                .enumerate()
                .map(|(i, v)| match i % 5 {
                    0 => plan_row(*v, 50),
                    1 => credit_row(*v, capped(0, 5000)),
                    2 => row(*v, percent(50), NOW - 3601),
                    3 => credit_row(*v, uncapped(99)),
                    _ => unread(*v),
                })
                .collect(),
        );
    }
    // Rows without plan limits take no slot, so they sit on top of five to
    // seven visible vendors rather than counting towards the five.
    for visible in 5..=7 {
        let mut rows: Vec<Row> = Vendor::ALL[..visible]
            .iter()
            .enumerate()
            .map(|(i, v)| match i % 3 {
                0 => plan_row(*v, 50),
                1 => credit_row(*v, capped(0, 5000)),
                _ => unread(*v),
            })
            .collect();
        rows.extend(
            Vendor::ALL[visible..]
                .iter()
                .map(|v| row(*v, Quota::NoPlanLimits, NOW)),
        );
        out.push(rows);
    }
    out
}

#[test]
fn the_width_never_exceeds_twenty_points() {
    for rows in mixes() {
        let visible = rows
            .iter()
            .filter(|r| {
                r.last_good
                    .as_ref()
                    .is_none_or(|reading| reading.quota != Quota::NoPlanLimits)
            })
            .count();
        assert!(
            (5..=8).contains(&visible),
            "{visible} visible vendors: {rows:?}"
        );
        let slots = slots(&rows, at(NOW));
        assert!(slots.len() <= 4, "{slots:?}");
        let icon = layout(&slots);
        assert!(
            icon.width <= 20.0,
            "{} pt for {slots:?}",
            icon.width
        );
        assert!(icon.height <= 14.0, "{} pt high", icon.height);
    }
}
