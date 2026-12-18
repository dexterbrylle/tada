use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ai_quota::model::{
    Activity, CreditKind, Credits, Currency, Disclosure, Label, Pool, ProbeError, Quota, Reading,
    Reset, ResetCredit, Row, Vendor, Window,
};
use ai_quota::{icon, menu};
use block2::RcBlock;
use objc2::{rc::autoreleasepool, AnyThread};
use objc2_app_kit::{
    NSAffineTransformNSAppKitAdditions, NSAppearance, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace,
    NSColor, NSCompositingOperation, NSGraphicsContext, NSImage, NSImageCacheMode,
    NSRectFillUsingOperation,
};
use objc2_foundation::{NSAffineTransform, NSDictionary, NSPoint, NSRect, NSString, NSTimeZone};

// 2026-12-13 21:09 in Asia/Manila.
const NOW: i64 = 1_797_167_340;
const SATURDAY: i64 = NOW + 5 * 86_400 + 10 * 3600 + 51 * 60;
const SUNDAY: i64 = SATURDAY + 16 * 3600;
const CREDIT_EXPIRY: i64 = SATURDAY + 7 * 86_400;

#[derive(Clone, Copy)]
enum Scenario {
    Today,
    Low,
    Failed,
    Fewer,
    Five,
    Six,
    Eight,
    Empty,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Low => "low",
            Self::Failed => "failed",
            Self::Fewer => "fewer",
            Self::Five => "five",
            Self::Six => "six",
            Self::Eight => "eight",
            Self::Empty => "empty",
        }
    }

    /// Made-up session counts for the Today line, in the screenshot scenarios.
    fn activity(self, now: SystemTime) -> Vec<(Vendor, Activity, SystemTime)> {
        let counts = |sessions, requests| Activity {
            sessions,
            more: false,
            requests,
        };
        match self {
            Self::Today | Self::Low | Self::Five | Self::Six | Self::Eight => vec![
                (Vendor::Claude, counts(6, Some(65)), now),
                (Vendor::Codex, counts(25, None), now),
                (Vendor::Antigravity, counts(14, None), now),
            ],
            Self::Failed | Self::Fewer | Self::Empty => Vec::new(),
        }
    }

    fn rows(self) -> Vec<Row> {
        let credit = ResetCredit {
            count: 1,
            expires_at: Some(CREDIT_EXPIRY),
        };
        let claude = |short, week, minutes| plan(None, Some((short, minutes)), (week, SATURDAY));
        let codex =
            |short, week, minutes| plan(None, Some((short, minutes)), (week, SUNDAY + 9 * 3600));
        let agy = |short, week, minutes| Quota::Pools {
            pools: vec![
                plan(Some("Gemini"), Some((short, minutes)), (week, SUNDAY)),
                plan(Some("Claude and GPT"), None, (0, SUNDAY)),
            ],
            reset_credit: None,
            extra_credits: None,
        };
        let balance = |cents| {
            row(
                Vendor::DeepSeek,
                Quota::Credits(Credits::prepaid_usd(cents, true)),
            )
        };
        match self {
            Self::Today => vec![
                row(Vendor::Claude, pools(claude(97, 98, 171), None)),
                row(Vendor::Codex, pools(codex(98, 99, 298), Some(credit))),
                row(Vendor::Antigravity, agy(99, 95, 298)),
                balance(301),
            ],
            Self::Low => vec![
                row(
                    Vendor::Claude,
                    pools(with_opus(claude(12, 41, 80), 60), None),
                ),
                row(Vendor::Codex, pools(codex(63, 8, 185), None)),
                row(Vendor::Antigravity, agy(72, 55, 160)),
                balance(62),
            ],
            Self::Failed => {
                let mut stale = row(Vendor::Claude, pools(claude(97, 98, 171), None));
                stale.last_good.as_mut().unwrap().read_at -= Duration::from_secs(75 * 60);
                stale.error = Some(ProbeError::Failed("Example refresh failed".into()));
                vec![
                    stale,
                    row(Vendor::Codex, pools(codex(0, 84, 72), Some(credit))),
                    row(Vendor::Antigravity, agy(99, 95, 298)),
                    balance(301),
                ]
            }
            Self::Fewer => vec![
                row(Vendor::Claude, pools(claude(76, 88, 198), None)),
                row(Vendor::Codex, Quota::NoPlanLimits),
            ],
            Self::Five => vec![
                row(Vendor::Claude, pools(claude(96, 86, 171), None)),
                row(Vendor::Codex, pools(codex(100, 91, 298), Some(credit))),
                row(Vendor::Antigravity, agy(97, 83, 298)),
                balance(1267),
                row(
                    Vendor::Moonshot,
                    Quota::Credits(Credits::prepaid_usd(0, true)),
                ),
            ],
            Self::Six => vec![
                row(
                    Vendor::Claude,
                    pools_with(claude(96, 86, 171), None, Some(usage_credits(1420, 5000))),
                ),
                row(Vendor::Codex, pools(codex(100, 91, 298), Some(credit))),
                row(Vendor::Antigravity, agy(97, 83, 298)),
                capped(Vendor::OpenCode, 3150, 5000),
                balance(1267),
                capped(Vendor::Omp, 1840, 2500),
            ],
            Self::Eight => vec![
                row(
                    Vendor::Claude,
                    pools_with(claude(96, 86, 171), None, Some(usage_credits(1420, 5000))),
                ),
                row(Vendor::Codex, pools(codex(100, 91, 298), Some(credit))),
                row(Vendor::Antigravity, agy(97, 83, 298)),
                capped(Vendor::OpenCode, 3150, 5000),
                capped(Vendor::Omp, 80, 200),
                row(Vendor::Kimi, pools(claude(74, 68, 198), None)),
                balance(1267),
                row(
                    Vendor::Moonshot,
                    Quota::Credits(Credits::prepaid_usd(640, true)),
                ),
            ],
            Self::Empty => Vec::new(),
        }
    }
}

fn plan(name: Option<&str>, session: Option<(u8, i64)>, week: (u8, i64)) -> Pool {
    let mut windows = Vec::new();
    if let Some((left_pct, minutes)) = session {
        windows.push(Window {
            label: Label::FiveHour,
            left_pct,
            resets: Reset::At(NOW + minutes * 60),
            in_icon: true,
        });
    }
    windows.push(Window {
        label: Label::Week,
        left_pct: week.0,
        resets: Reset::At(week.1),
        in_icon: true,
    });
    Pool {
        name: name.map(str::to_owned),
        windows,
    }
}

/// Claude's single-model weekly line, on the same clock as its Week window.
fn with_opus(mut pool: Pool, left_pct: u8) -> Pool {
    let resets = pool
        .windows
        .iter()
        .find(|window| window.label == Label::Week)
        .map(|window| window.resets.clone())
        .expect("a plan has a Week window");
    pool.windows.push(Window {
        label: Label::Other("Opus".into()),
        left_pct,
        resets,
        in_icon: false,
    });
    pool
}

fn pools(pool: Pool, reset_credit: Option<ResetCredit>) -> Quota {
    pools_with(pool, reset_credit, None)
}

fn pools_with(
    pool: Pool,
    reset_credit: Option<ResetCredit>,
    extra_credits: Option<Credits>,
) -> Quota {
    Quota::Pools {
        pools: vec![pool],
        reset_credit,
        extra_credits,
    }
}

fn usage_credits(remaining: u32, limit: u32) -> Credits {
    Credits {
        remaining_cents: remaining,
        limit_cents: Some(limit),
        currency: Currency::Usd,
        available: true,
        resets: Reset::Text("1 Jan".into()),
        kind: CreditKind::UsageCredits,
    }
}

fn capped(vendor: Vendor, remaining: u32, limit: u32) -> Row {
    row(vendor, Quota::Credits(usage_credits(remaining, limit)))
}

fn row(vendor: Vendor, quota: Quota) -> Row {
    Row {
        vendor,
        last_good: Some(Reading {
            quota,
            read_at: UNIX_EPOCH + Duration::from_secs(NOW as u64),
        }),
        error: None,
    }
}

fn write_png(
    path: &Path,
    image: &NSImage,
    scale: f64,
    dark: bool,
    template: bool,
) -> io::Result<()> {
    let size = image.size();
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(),
            (size.width * scale).ceil() as isize, (size.height * scale).ceil() as isize,
            8, 4, true, false, NSCalibratedRGBColorSpace, 0, 0,
        )
    }.ok_or_else(|| io::Error::other("could not allocate bitmap"))?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)
        .ok_or_else(|| io::Error::other("could not create bitmap context"))?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    let transform = NSAffineTransform::transform();
    transform.scaleBy(scale);
    transform.concat();
    let bounds = NSRect::new(NSPoint::ZERO, size);
    NSRectFillUsingOperation(bounds, NSCompositingOperation::Clear);
    image.setCacheMode(NSImageCacheMode::Never);
    image.drawInRect(bounds);
    if dark && template {
        NSColor::whiteColor().setFill();
        NSRectFillUsingOperation(bounds, NSCompositingOperation::SourceAtop);
    }
    let background = if dark { 0.11 } else { 0.96 };
    NSColor::colorWithCalibratedWhite_alpha(background, 1.0).setFill();
    NSRectFillUsingOperation(bounds, NSCompositingOperation::DestinationOver);
    NSGraphicsContext::restoreGraphicsState_class();

    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or_else(|| io::Error::other("could not encode PNG"))?;
    let png = png.to_vec();
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => io::Write::write_all(&mut file, &png),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::read(path)? == png {
                Ok(())
            } else {
                Err(io::Error::new(
                    error.kind(),
                    format!("{} already exists with different contents", path.display()),
                ))
            }
        }
        Err(error) => Err(error),
    }
}

fn render(out: &Path, scenario: Scenario, dark: bool) -> io::Result<()> {
    autoreleasepool(|_| {
        let appearance_name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        let appearance = NSAppearance::appearanceNamed(appearance_name)
            .ok_or_else(|| io::Error::other("AppKit appearance unavailable"))?;
        let result = std::cell::RefCell::new(Ok(()));
        let draw = RcBlock::new(|| {
            let rows = scenario.rows();
            let now = UNIX_EPOCH + Duration::from_secs(NOW as u64);
            let theme = if dark { "dark" } else { "light" };
            let prefix = format!("{}-{theme}", scenario.name());
            *result.borrow_mut() = write_png(
                &out.join(format!("{prefix}-icon.png")),
                &icon::image(&icon::slots(&rows, now)),
                8.0,
                dark,
                true,
            )
            .and_then(|()| {
                let all = menu::Preview {
                    disclosure: Disclosure::All,
                    ..menu::Preview::default()
                };
                for (suffix, state) in [
                    ("", all),
                    ("-collapsed", menu::Preview::default()),
                    (
                        "-single-claude",
                        menu::Preview {
                            disclosure: Disclosure::Single(Vendor::Claude),
                            ..menu::Preview::default()
                        },
                    ),
                    (
                        "-single-antigravity-hover-codex",
                        menu::Preview {
                            disclosure: Disclosure::Single(Vendor::Antigravity),
                            hovered: Some(Vendor::Codex),
                            ..menu::Preview::default()
                        },
                    ),
                    (
                        "-all-hover-toggle",
                        menu::Preview {
                            toggle_hovered: true,
                            ..all
                        },
                    ),
                ] {
                    let image =
                        menu::preview_with_activity(&rows, &scenario.activity(now), now, &state);
                    for (scale, resolution) in [(2.0, ""), (1.0, "-1x")] {
                        write_png(
                            &out.join(format!("{prefix}-menu{suffix}{resolution}.png")),
                            &image,
                            scale,
                            dark,
                            false,
                        )?;
                    }
                }
                Ok(())
            });
        });
        appearance.performAsCurrentDrawingAppearance(&draw);
        drop(draw);
        result.into_inner()
    })
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args
        .next()
        .filter(|_| args.next().is_none())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "usage: render OUT_DIR"))?;
    let out = Path::new(&output);
    fs::create_dir_all(out)?;
    let zone = NSTimeZone::timeZoneWithName(&NSString::from_str("Asia/Manila"))
        .ok_or_else(|| io::Error::other("Asia/Manila unavailable"))?;
    NSTimeZone::setDefaultTimeZone(&zone);
    for scenario in [
        Scenario::Today,
        Scenario::Low,
        Scenario::Failed,
        Scenario::Fewer,
        Scenario::Five,
        Scenario::Six,
        Scenario::Eight,
        Scenario::Empty,
    ] {
        render(out, scenario, false)?;
        render(out, scenario, true)?;
    }
    Ok(())
}
