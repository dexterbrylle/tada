use std::time::SystemTime;

use ai_quota::model::{
    CreditKind, Credits, Currency, Label, Pool, ProbeError, Quota, Reading, Reset, Vendor, Window,
};
use ai_quota::notify::{
    AlertTier, BannerQueue, QuotaAlert, QuotaNotifier, WindowKind, BANNER_DURATION_SECS,
};

const NOW: i64 = 1_797_170_400;

fn window(label: Label, left_pct: u8, resets: Reset) -> Window {
    Window {
        label,
        left_pct,
        resets,
        in_icon: true,
    }
}

fn pool(name: Option<&str>, windows: Vec<Window>) -> Pool {
    Pool {
        name: name.map(str::to_string),
        windows,
    }
}

fn reading(pools: Vec<Pool>) -> Reading {
    Reading {
        quota: Quota::Pools {
            pools,
            reset_credit: None,
            extra_credits: None,
        },
        read_at: SystemTime::UNIX_EPOCH,
    }
}

fn five(left: u8) -> Reading {
    reading(vec![pool(
        None,
        vec![window(Label::FiveHour, left, Reset::Unknown)],
    )])
}

fn weekly(left: u8) -> Reading {
    reading(vec![pool(
        None,
        vec![window(Label::Week, left, Reset::Unknown)],
    )])
}

fn sample_alert(id: &str) -> QuotaAlert {
    QuotaAlert {
        vendor: Vendor::Claude,
        pool: None,
        window: WindowKind::FiveHour,
        tier: AlertTier::Approaching,
        left_pct: 25,
        title: format!("title {id}"),
        body: format!("body {id}"),
        critical: false,
    }
}

#[test]
fn banner_duration_is_five_seconds() {
    assert_eq!(BANNER_DURATION_SECS, 5.0);
}

#[test]
fn five_hour_thresholds_fire_once() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());

    let alerts = notifier.observe(Vendor::Claude, &five(20), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].window, WindowKind::FiveHour);
    assert_eq!(alerts[0].tier, AlertTier::Approaching);
    assert_eq!(alerts[0].title, "Claude · 5-hour quota");
    assert_eq!(alerts[0].body, "20% left");
    assert!(!alerts[0].critical);

    assert!(notifier.observe(Vendor::Claude, &five(20), NOW).is_empty());
    assert!(notifier.observe(Vendor::Claude, &five(15), NOW).is_empty());

    let alerts = notifier.observe(Vendor::Claude, &five(5), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);
    assert_eq!(alerts[0].body, "5% left");
    assert!(alerts[0].critical);

    assert!(notifier.observe(Vendor::Claude, &five(4), NOW).is_empty());

    let alerts = notifier.observe(Vendor::Claude, &five(0), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
    assert_eq!(alerts[0].body, "Used up");
    assert!(alerts[0].critical);

    assert!(notifier.observe(Vendor::Claude, &five(0), NOW).is_empty());
}

#[test]
fn five_hour_boundaries_are_inclusive_where_specified() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    assert!(notifier.observe(Vendor::Claude, &five(26), NOW).is_empty());

    let alerts = notifier.observe(Vendor::Claude, &five(25), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Approaching);
    assert_eq!(alerts[0].body, "25% left");

    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(6), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Approaching);
}

#[test]
fn five_hour_skips_intermediate_tiers() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(3), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);
    assert_eq!(alerts[0].body, "3% left");
    assert!(alerts[0].critical);

    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(0), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
    assert_eq!(alerts[0].body, "Used up");
}

#[test]
fn weekly_thresholds_fire_once() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(80), NOW)
        .is_empty());

    let alerts = notifier.observe(Vendor::Claude, &weekly(50), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].window, WindowKind::Week);
    assert_eq!(alerts[0].tier, AlertTier::Approaching);
    assert_eq!(alerts[0].title, "Claude · Weekly quota");
    assert_eq!(alerts[0].body, "50% left");
    assert!(!alerts[0].critical);

    assert!(notifier
        .observe(Vendor::Claude, &weekly(40), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(25), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);
    assert_eq!(alerts[0].body, "25% left");
    assert!(!alerts[0].critical);

    assert!(notifier
        .observe(Vendor::Claude, &weekly(10), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
    assert_eq!(alerts[0].body, "1% left");
    assert!(alerts[0].critical);

    // 0% is the same weekly 1% tier and must not fire twice.
    assert!(notifier.observe(Vendor::Claude, &weekly(0), NOW).is_empty());
    assert!(notifier.observe(Vendor::Claude, &weekly(0), NOW).is_empty());
}

#[test]
fn weekly_skips_intermediate_tiers_and_covers_zero() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
    assert_eq!(alerts[0].body, "1% left");

    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(0), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
    assert_eq!(alerts[0].body, "Used up");
    assert!(alerts[0].critical);
    assert!(notifier.observe(Vendor::Claude, &weekly(0), NOW).is_empty());
}

#[test]
fn startup_baseline_suppresses_already_low_quota() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(20), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(5), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);

    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(0), NOW).is_empty());
    assert!(notifier.observe(Vendor::Claude, &five(0), NOW).is_empty());

    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(10), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
}

#[test]
fn steady_values_do_not_refire() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    assert_eq!(notifier.observe(Vendor::Claude, &five(20), NOW).len(), 1);
    for left in [20, 20, 20, 18, 17, 6] {
        assert!(
            notifier
                .observe(Vendor::Claude, &five(left), NOW)
                .is_empty(),
            "left={left}"
        );
    }
    assert_eq!(notifier.observe(Vendor::Claude, &five(5), NOW).len(), 1);
    for left in [5, 5, 4, 1] {
        assert!(
            notifier
                .observe(Vendor::Claude, &five(left), NOW)
                .is_empty(),
            "left={left}"
        );
    }
    assert_eq!(notifier.observe(Vendor::Claude, &five(0), NOW).len(), 1);
    for _ in 0..3 {
        assert!(notifier.observe(Vendor::Claude, &five(0), NOW).is_empty());
    }
}

#[test]
fn reset_rearms_after_quota_rises() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    assert_eq!(notifier.observe(Vendor::Claude, &five(25), NOW).len(), 1);
    assert!(notifier.observe(Vendor::Claude, &five(60), NOW).is_empty());
    assert_eq!(notifier.observe(Vendor::Claude, &five(25), NOW).len(), 1);
    assert_eq!(notifier.observe(Vendor::Claude, &five(5), NOW).len(), 1);
    assert!(notifier.observe(Vendor::Claude, &five(50), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(20), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Approaching);
}

#[test]
fn weekly_reset_rearms_after_used_up() {
    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(80), NOW)
        .is_empty());
    assert_eq!(notifier.observe(Vendor::Claude, &weekly(0), NOW).len(), 1);
    assert!(notifier.observe(Vendor::Claude, &weekly(2), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);
}

#[test]
fn newer_reset_timestamp_updates_without_alerting() {
    let mut notifier = QuotaNotifier::default();
    let base = || {
        reading(vec![pool(
            None,
            vec![window(Label::FiveHour, 20, Reset::At(NOW + 3600))],
        )])
    };
    let refreshed = || {
        reading(vec![pool(
            None,
            vec![window(Label::FiveHour, 20, Reset::At(NOW + 7200))],
        )])
    };
    let dropped = || {
        reading(vec![pool(
            None,
            vec![window(Label::FiveHour, 5, Reset::At(NOW + 7200))],
        )])
    };
    assert!(notifier.observe(Vendor::Claude, &base(), NOW).is_empty());
    assert!(notifier
        .observe(Vendor::Claude, &refreshed(), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &dropped(), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);
}

#[test]
fn multi_vendor_and_multi_pool_are_isolated() {
    let mut notifier = QuotaNotifier::default();
    let antigravity = |gemini: u8, claude_gpt: u8| {
        reading(vec![
            pool(
                Some("Gemini"),
                vec![window(Label::Week, gemini, Reset::Unknown)],
            ),
            pool(
                Some("Claude and GPT"),
                vec![window(Label::Week, claude_gpt, Reset::Unknown)],
            ),
        ])
    };
    assert!(notifier
        .observe(Vendor::Antigravity, &antigravity(80, 80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Antigravity, &antigravity(25, 80), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].vendor, Vendor::Antigravity);
    assert_eq!(alerts[0].pool.as_deref(), Some("Gemini"));
    assert_eq!(alerts[0].title, "Antigravity (Gemini) · Weekly quota");

    let alerts = notifier.observe(Vendor::Antigravity, &antigravity(25, 1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].pool.as_deref(), Some("Claude and GPT"));
    assert_eq!(
        alerts[0].title,
        "Antigravity (Claude and GPT) · Weekly quota"
    );

    let alerts = notifier.observe(Vendor::Antigravity, &antigravity(0, 1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].pool.as_deref(), Some("Gemini"));
    assert_eq!(alerts[0].tier, AlertTier::Critical);

    let codex_five = |left: u8| five(left);
    assert!(notifier
        .observe(Vendor::Codex, &codex_five(80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Codex, &codex_five(5), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].vendor, Vendor::Codex);
    assert_eq!(alerts[0].title, "Codex · 5-hour quota");

    // The Claude state is untouched and still steady at its last readings.
    assert!(notifier
        .observe(Vendor::Antigravity, &antigravity(0, 1), NOW)
        .is_empty());

    let mut notifier = QuotaNotifier::default();
    let both = |five_hour: u8, week: u8| {
        reading(vec![pool(
            None,
            vec![
                window(Label::FiveHour, five_hour, Reset::Unknown),
                window(Label::Week, week, Reset::Unknown),
            ],
        )])
    };
    assert!(notifier
        .observe(Vendor::Claude, &both(80, 80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &both(25, 80), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].window, WindowKind::FiveHour);
    let alerts = notifier.observe(Vendor::Claude, &both(25, 50), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].window, WindowKind::Week);
}

#[test]
fn multiple_crossings_in_one_reading_emit_several_alerts() {
    let mut notifier = QuotaNotifier::default();
    let reading = |left: u8| {
        reading(vec![
            pool(
                Some("Gemini"),
                vec![window(Label::Week, left, Reset::Unknown)],
            ),
            pool(
                Some("Claude and GPT"),
                vec![window(Label::Week, left, Reset::Unknown)],
            ),
        ])
    };
    assert!(notifier
        .observe(Vendor::Antigravity, &reading(80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Antigravity, &reading(25), NOW);
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts[0].pool.as_deref(), Some("Gemini"));
    assert_eq!(alerts[1].pool.as_deref(), Some("Claude and GPT"));
}

#[test]
fn copy_and_severity_flags() {
    let mut notifier = QuotaNotifier::default();
    let with_text = |left: u8, text: &str| {
        reading(vec![pool(
            None,
            vec![window(Label::FiveHour, left, Reset::Text(text.into()))],
        )])
    };
    assert!(notifier
        .observe(Vendor::Claude, &with_text(80, "1:13am"), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &with_text(25, "1:13am"), NOW);
    assert_eq!(alerts[0].title, "Claude · 5-hour quota");
    assert_eq!(alerts[0].body, "25% left · Resets 1:13am");
    assert!(!alerts[0].critical);

    let mut notifier = QuotaNotifier::default();
    let named_week = |left: u8, resets: Reset| {
        reading(vec![pool(
            Some("Gemini"),
            vec![window(Label::Week, left, resets)],
        )])
    };
    assert!(notifier
        .observe(
            Vendor::Antigravity,
            &named_week(80, Reset::Text("Sun 20 Dec".into())),
            NOW,
        )
        .is_empty());
    let alerts = notifier.observe(
        Vendor::Antigravity,
        &named_week(1, Reset::Text("Sun 20 Dec".into())),
        NOW,
    );
    assert_eq!(alerts[0].title, "Antigravity (Gemini) · Weekly quota");
    assert_eq!(alerts[0].body, "1% left · Resets Sun 20 Dec");
    assert!(alerts[0].critical);

    let mut notifier = QuotaNotifier::default();
    assert!(notifier.observe(Vendor::Claude, &five(80), NOW).is_empty());
    let alerts = notifier.observe(Vendor::Claude, &five(5), NOW);
    assert_eq!(alerts[0].body, "5% left");
    assert!(alerts[0].critical);

    let mut notifier = QuotaNotifier::default();
    assert!(notifier
        .observe(Vendor::Claude, &weekly(80), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &weekly(50), NOW);
    assert_eq!(alerts[0].body, "50% left");
    assert!(!alerts[0].critical);
}

#[test]
fn other_labels_credits_and_no_plan_limits_are_ignored() {
    let mut notifier = QuotaNotifier::default();
    let other = |left: u8| {
        reading(vec![pool(
            None,
            vec![window(Label::Other("Extra".into()), left, Reset::Unknown)],
        )])
    };
    assert!(notifier.observe(Vendor::Claude, &other(80), NOW).is_empty());
    assert!(notifier.observe(Vendor::Claude, &other(0), NOW).is_empty());

    let mut notifier = QuotaNotifier::default();
    let credits = Reading {
        quota: Quota::Credits(Credits {
            remaining_cents: 0,
            limit_cents: Some(1000),
            currency: Currency::Usd,
            available: true,
            resets: Reset::Unknown,
            kind: CreditKind::ApiCredits,
        }),
        read_at: SystemTime::UNIX_EPOCH,
    };
    assert!(notifier.observe(Vendor::DeepSeek, &credits, NOW).is_empty());
    assert!(notifier.observe(Vendor::DeepSeek, &credits, NOW).is_empty());

    let no_limits = Reading {
        quota: Quota::NoPlanLimits,
        read_at: SystemTime::UNIX_EPOCH,
    };
    assert!(notifier.observe(Vendor::Codex, &no_limits, NOW).is_empty());
    assert!(notifier.observe(Vendor::Codex, &no_limits, NOW).is_empty());
}

#[test]
fn probe_errors_are_ignored_without_touching_state() {
    let mut notifier = QuotaNotifier::default();
    let failure = ProbeError::Failed("no reply".into());
    assert!(notifier
        .observe_result(Vendor::Claude, Err(&failure), NOW)
        .is_empty());
    // The error did not establish a baseline: the first successful reading is
    // still treated as startup and stays silent.
    assert!(notifier
        .observe_result(Vendor::Claude, Ok(&five(5)), NOW)
        .is_empty());
    let alerts = notifier.observe_result(Vendor::Claude, Ok(&five(0)), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);

    assert!(notifier
        .observe_result(Vendor::Claude, Err(&failure), NOW)
        .is_empty());
    assert!(notifier
        .observe_result(Vendor::Claude, Ok(&five(0)), NOW)
        .is_empty());
}

#[test]
fn banner_queue_is_fifo_dedups_and_clears() {
    let mut queue = BannerQueue::new();
    assert!(queue.is_empty());
    assert_eq!(queue.current(), None);
    assert!(queue.pending().is_empty());

    let a = sample_alert("a");
    let b = sample_alert("b");
    let c = sample_alert("c");
    queue.enqueue(a.clone());
    assert_eq!(queue.current(), Some(&a));
    assert!(queue.pending().is_empty());

    queue.enqueue(b.clone());
    queue.enqueue(b.clone());
    queue.enqueue(c.clone());
    queue.enqueue(a.clone());
    assert_eq!(queue.pending().len(), 2);
    assert_eq!(queue.pending().front(), Some(&b));
    assert_eq!(queue.pending().back(), Some(&c));
    assert_eq!(queue.current(), Some(&a));

    assert_eq!(queue.dismiss(), Some(b.clone()));
    assert_eq!(queue.current(), Some(&b));
    assert_eq!(queue.pending().len(), 1);
    // Enqueueing the active alert again does not add a duplicate.
    queue.enqueue(b.clone());
    assert_eq!(queue.pending().len(), 1);
    // Enqueueing an already-pending alert does not add a duplicate.
    queue.enqueue(c.clone());
    assert_eq!(queue.pending().len(), 1);

    assert_eq!(queue.dismiss(), Some(c.clone()));
    assert_eq!(queue.current(), Some(&c));
    assert!(queue.pending().is_empty());
    assert_eq!(queue.dismiss(), None);
    assert_eq!(queue.current(), None);
    assert!(queue.is_empty());

    queue.enqueue(a.clone());
    queue.enqueue(b);
    assert_eq!(queue.current(), Some(&a));
    assert_eq!(queue.pending().len(), 1);
    queue.clear();
    assert!(queue.is_empty());
    assert_eq!(queue.current(), None);
    assert!(queue.pending().is_empty());

    queue.enqueue(c.clone());
    assert_eq!(queue.current(), Some(&c));
}

#[test]
fn duplicate_unnamed_pools_do_not_collide() {
    let mut notifier = QuotaNotifier::default();
    let unnamed = |first: u8, second: u8| {
        reading(vec![
            pool(None, vec![window(Label::Week, first, Reset::Unknown)]),
            pool(None, vec![window(Label::Week, second, Reset::Unknown)]),
        ])
    };
    assert!(notifier
        .observe(Vendor::Antigravity, &unnamed(80, 25), NOW)
        .is_empty());
    assert!(notifier
        .observe(Vendor::Antigravity, &unnamed(80, 25), NOW)
        .is_empty());

    let alerts = notifier.observe(Vendor::Antigravity, &unnamed(25, 25), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].left_pct, 25);

    let alerts = notifier.observe(Vendor::Antigravity, &unnamed(25, 1), NOW);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].left_pct, 1);
}

#[test]
fn elapsed_reset_cycle_fires_for_new_cycle_in_threshold() {
    let mut notifier = QuotaNotifier::default();
    let at = |left: u8, reset_at: i64| {
        reading(vec![pool(
            None,
            vec![window(Label::FiveHour, left, Reset::At(reset_at))],
        )])
    };
    assert!(notifier
        .observe(Vendor::Claude, &at(80, NOW + 3600), NOW)
        .is_empty());
    let alerts = notifier.observe(Vendor::Claude, &at(0, NOW + 3600), NOW + 100);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Critical);

    let alerts = notifier.observe(Vendor::Claude, &at(5, NOW + 4000 + 18000), NOW + 4000);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].tier, AlertTier::Low);
    assert_eq!(alerts[0].left_pct, 5);

    assert!(notifier
        .observe(Vendor::Claude, &at(5, NOW + 4000 + 18000), NOW + 4060)
        .is_empty());
}
