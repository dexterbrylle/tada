use ai_quota::menu::*;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn gauge_fill() {
    for (pct, h) in [(0, 0.0), (1, 5.5), (11, 5.5), (12, 5.28), (50, 22.0), (100, 44.0)] {
        let got = gauge_fill_height(pct);
        assert!(close(got, h), "{pct}% gave {got}");
    }
}

#[test]
fn gauge_columns_split_312pt_evenly() {
    for n in 1..=4 {
        let got = gauge_columns(n);
        assert_eq!(got.len(), n);
        let width = 312.0 / n as f64;
        for (i, (x, w)) in got.into_iter().enumerate() {
            assert!(close(x, 12.0 + i as f64 * width) && close(w, width), "{n}: {i} {x} {w}");
        }
    }
}

#[test]
fn values() {
    assert_eq!(value_text(0), "Used up");
    assert_eq!(value_text(1), "1%");
    assert_eq!(value_text(97), "97%");
    assert_eq!(value_text(100), "100%");
}
