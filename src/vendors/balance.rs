//! The one balance call shared by the prepaid vendors: Pi's auth file, the key
//! checks, the curl spec and the cents parser. Only the vendor name, the auth
//! entry and the URL differ.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;

use crate::model::{ProbeError, Vendor};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec};

pub const COMMAND_KEY_NOTICE: &str = "Key is stored by a command, not supported";

/// A balance reply is a single small request, so it gets a shorter leash than
/// a CLI probe. curl stops at 10 s; the process is killed at 12 s.
const MAX_TIME_SECONDS: u32 = 10;
pub const TIMEOUT: Duration = Duration::from_secs(12);

pub fn failed(reason: String) -> ProbeError {
    ProbeError::Failed(reason)
}

/// Reads a decimal amount as whole cents. Digits past the second decimal place
/// are dropped rather than rounded, a negative balance is zero, and a JSON
/// number that prints with an exponent (1e-5) is read as the decimal it means.
pub fn cents_from_text(text: &str) -> Option<u32> {
    let text = text.trim();
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(index) => {
            let (mantissa, tail) = unsigned.split_at(index);
            let tail = &tail[1..];
            let (negative_exp, digits) = match tail.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, tail.strip_prefix('+').unwrap_or(tail)),
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            // Anything this long overflows a balance whatever the mantissa is.
            let value = if digits.len() > 6 {
                1_000_000
            } else {
                digits.parse::<i64>().ok()?
            };
            (mantissa, if negative_exp { -value } else { value })
        }
        None => (unsigned, 0),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (mantissa, ""),
    };
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // "", "-" and "-." hold no digit, so they are not numbers at all.
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if negative {
        return Some(0);
    }
    let point = whole.len() as i64 + exponent;
    let digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
    let mut value: u128 = 0;
    if point > 0 {
        let integer_digits = (point as usize).min(digits.len());
        for &byte in &digits[..integer_digits] {
            value = value * 10 + u128::from(byte - b'0');
            if value > u128::from(u32::MAX) {
                return Some(u32::MAX);
            }
        }
        // Digits past the end of the mantissa are zeros.
        let zeros = point as usize - integer_digits;
        if zeros > 12 {
            return Some(if value == 0 { 0 } else { u32::MAX });
        }
        for _ in 0..zeros {
            value *= 10;
            if value > u128::from(u32::MAX) {
                return Some(u32::MAX);
            }
        }
    }
    // A negative point means leading zeros before the mantissa's first digit.
    let digit_at = |index: i64| -> u128 {
        if index < 0 {
            return 0;
        }
        digits
            .get(index as usize)
            .map_or(0, |byte| u128::from(byte - b'0'))
    };
    let cents = value * 100 + digit_at(point) * 10 + digit_at(point + 1);
    Some(cents.min(u128::from(u32::MAX)) as u32)
}

/// A JSON string or number as cents. The caller decides which is allowed.
pub fn cents_from_value(value: &Value) -> Option<u32> {
    match value {
        Value::String(text) => cents_from_text(text),
        Value::Number(number) => cents_from_text(&number.to_string()),
        _ => None,
    }
}

/// A key is pasted into a curl config file, so anything that could end the line
/// or the quoted string would let the key inject config. Such a key is refused.
fn check_key(vendor: &str, key: &str) -> Result<(), ProbeError> {
    if key.is_empty() {
        return Err(failed(format!("the {vendor} key is empty")));
    }
    if key.starts_with('!') {
        return Err(ProbeError::Notice(COMMAND_KEY_NOTICE.to_string()));
    }
    if key
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control() || c == '\u{7f}')
    {
        return Err(failed(format!(
            "the {vendor} key has characters that cannot be used"
        )));
    }
    Ok(())
}

/// Borrow just the two supported entries while validating the whole file.
/// Detection needs only their shapes. Read the current key immediately
/// before its request, so a logout during a long CLI probe takes effect.
#[derive(Default, Deserialize)]
struct PiAuth<'a> {
    #[serde(borrow)]
    deepseek: Option<&'a RawValue>,
    #[serde(borrow)]
    moonshotai: Option<&'a RawValue>,
}

impl<'a> PiAuth<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, serde_json::Error> {
        // Serde also accepts positional arrays for structs. Only a named
        // object may associate credentials with a provider.
        if !super::starts_object(bytes) {
            serde_json::from_slice::<serde::de::IgnoredAny>(bytes)?;
            return Ok(Self::default());
        }
        serde_json::from_slice(bytes)
    }

    fn object(&self, provider: &str) -> Option<&'a str> {
        let raw = match provider {
            "deepseek" => self.deepseek?,
            "moonshotai" => self.moonshotai?,
            _ => return None,
        };
        raw.get().starts_with('{').then(|| raw.get())
    }

    fn key(&self, provider: &str) -> Option<String> {
        #[derive(Deserialize)]
        struct Entry {
            key: String,
        }
        let entry: Entry = serde_json::from_str(self.object(provider)?).ok()?;
        Some(entry.key)
    }
}

fn read_auth(home: &Path) -> std::io::Result<Vec<u8>> {
    super::read_state_file(&home.join(".pi/agent/auth.json"))
}

/// Missing means logged out. A read or parse error may just be Pi rewriting
/// the file, so leave the previously detected providers alone.
pub(crate) fn providers(home: &Path) -> Option<[(Vendor, bool); 2]> {
    let contents = read_auth(home);
    let auth = match contents.as_deref() {
        Ok(bytes) => PiAuth::parse(bytes).ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PiAuth::default(),
        Err(_) => return None,
    };
    Some([
        (Vendor::DeepSeek, auth.object("deepseek").is_some()),
        (Vendor::Moonshot, auth.object("moonshotai").is_some()),
    ])
}

fn read_key(home: &Path, vendor: &str, provider: &str) -> Result<String, ProbeError> {
    let bytes =
        read_auth(home).map_err(|_| failed(format!("no {vendor} key in Pi's auth.json")))?;
    let key = PiAuth::parse(&bytes)
        .map_err(|_| failed("Pi's auth.json is not readable".into()))?
        .key(provider)
        .ok_or_else(|| failed(format!("no {vendor} key in Pi's auth.json")))?;
    check_key(vendor, &key)?;
    Ok(key)
}

/// The balance call for one vendor. `provider` is the entry in Pi's auth.json;
/// `vendor` is only used in error texts, which never mention the key.
pub fn spec(
    vendor: &str,
    provider: &str,
    url: &str,
    home: &Path,
    env: &ProbeEnv,
) -> Result<ProbeSpec, ProbeError> {
    let key = read_key(home, vendor, provider)?;
    // The key travels on stdin so it never appears in the process list.
    // -q first: curl also reads ~/.curlrc before its arguments, and a proxy or
    // url setting there would receive the key. -q is only honoured first.
    let config = format!(
        "silent\nshow-error\nfail\nmax-time = {MAX_TIME_SECONDS}\nproto = \"=https\"\nmax-redirs = 0\nurl = \"{url}\"\nheader = \"Authorization: Bearer {key}\"\n"
    );
    Ok(ProbeSpec {
        program: PathBuf::from("/usr/bin/curl"),
        args: vec![
            OsString::from("-q"),
            OsString::from("-K"),
            OsString::from("-"),
        ],
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Bytes(config.into_bytes()),
        timeout: TIMEOUT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cents_are_truncated_not_rounded() {
        assert_eq!(cents_from_text("3.01"), Some(301));
        assert_eq!(cents_from_text("0"), Some(0));
        assert_eq!(cents_from_text("0.4"), Some(40));
        assert_eq!(cents_from_text("0.29"), Some(29));
        assert_eq!(cents_from_text("0.099"), Some(9));
        assert_eq!(cents_from_text("3.0199"), Some(301));
        assert_eq!(cents_from_text("12"), Some(1200));
        assert_eq!(cents_from_text("-2.50"), Some(0));
        assert_eq!(cents_from_text("-0.01"), Some(0));
        assert_eq!(cents_from_text(" 3.01 "), Some(301));
        assert_eq!(cents_from_text("3."), Some(300));
        assert_eq!(cents_from_text("3.00001"), Some(300));
    }

    #[test]
    fn an_exponent_is_the_decimal_it_means() {
        assert_eq!(cents_from_text("1e-5"), Some(0));
        assert_eq!(cents_from_text("1E-5"), Some(0));
        assert_eq!(cents_from_text("1e-2"), Some(1));
        assert_eq!(cents_from_text("4.958894e1"), Some(4958));
        assert_eq!(cents_from_text("4300000000.0"), Some(u32::MAX));
        assert_eq!(cents_from_text("1e18"), Some(u32::MAX));
        assert_eq!(cents_from_text("1e300"), Some(u32::MAX));
        assert_eq!(cents_from_text("1e+3"), Some(100000));
        assert_eq!(cents_from_text("3.5e-2"), Some(3));
        assert_eq!(cents_from_text("3.5e-3"), Some(0));
        assert_eq!(cents_from_text("0e1000000"), Some(0));
        assert_eq!(cents_from_text("-1e5"), Some(0));
        assert_eq!(cents_from_text("1e"), None);
        assert_eq!(cents_from_text("1e-"), None);
        assert_eq!(cents_from_text("1e1x"), None);
    }

    #[test]
    fn text_that_is_not_a_number_has_no_cents() {
        assert_eq!(cents_from_text(""), None);
        assert_eq!(cents_from_text("-"), None);
        assert_eq!(cents_from_text("-."), None);
        assert_eq!(cents_from_text("."), None);
        assert_eq!(cents_from_text("abc"), None);
        assert_eq!(cents_from_text("3.0x"), None);
        assert_eq!(cents_from_text("1_000"), None);
    }

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-balance-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join(".pi/agent")).unwrap();
        dir
    }

    fn env(home: &Path) -> ProbeEnv {
        ProbeEnv {
            home: home.to_path_buf(),
            work_dir: home.join("work"),
        }
    }

    fn write_key(home: &Path, provider: &str, key: &str) {
        let body = serde_json::json!({ provider: { "key": key } }).to_string();
        std::fs::write(home.join(".pi/agent/auth.json"), body).unwrap();
    }

    #[test]
    fn only_the_wanted_entry_and_its_key_are_kept() {
        let body = br#"{
            "openai-codex": {"type": "oauth", "access": "sk-other",
                "tokens": {"a": [1, {"b": "sk-nested"}]}},
            "deepseek": {"type": "api_key", "key": "sk-wanted",
                "extra": {"list": [true, null]}},
            "moonshotai": [{"key": "sk-in-array"}, 7]
        }"#;
        let auth = PiAuth::parse(body).unwrap();
        assert_eq!(auth.key("deepseek").as_deref(), Some("sk-wanted"));
        assert!(auth.object("absent").is_none());
        assert!(auth.object("moonshotai").is_none());
        assert!(auth.key("openai-codex").is_none());
    }

    #[test]
    fn a_break_after_the_wanted_entry_is_an_error() {
        assert!(PiAuth::parse(br#"{"deepseek": {"key": "sk-wanted"}, "other": {"#).is_err());
        assert!(PiAuth::parse(br#"{"deepseek": {"key": "sk-wanted"}}"#).is_ok());
        assert!(PiAuth::parse(b"not json").is_err());
        assert!(PiAuth::parse(b"[]").unwrap().object("deepseek").is_none());
    }

    #[test]
    fn positional_or_ambiguous_credentials_are_never_sent() {
        for bytes in [
            r#"[{"key":"wrong"},{"key":"wrong"}]"#,
            r#"{"deepseek":["wrong"]}"#,
            r#"{"deepseek":{"key":"one","key":"two"}}"#,
            r#"{"deepseek":{"key":"one"},"deepseek":{"key":"two"}}"#,
        ] {
            assert!(PiAuth::parse(bytes.as_bytes())
                .ok()
                .and_then(|auth| auth.key("deepseek"))
                .is_none());
        }
    }

    #[test]
    fn each_vendor_names_itself_in_its_errors() {
        let home = temp_home("names");
        write_key(&home, "moonshotai", "");
        let error = spec(
            "Moonshot",
            "moonshotai",
            "https://example.test",
            &home,
            &env(&home),
        )
        .err()
        .expect("expected an error");
        assert_eq!(error, failed("the Moonshot key is empty".to_string()));
        write_key(&home, "deepseek", "");
        let error = spec(
            "DeepSeek",
            "deepseek",
            "https://example.test",
            &home,
            &env(&home),
        )
        .err()
        .expect("expected an error");
        assert_eq!(error, failed("the DeepSeek key is empty".to_string()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_key_stays_out_of_every_error() {
        let home = temp_home("secret");
        for key in ["sk-SECRET\"x", "sk-SECRET\\x", "sk-SECRET\nx"] {
            write_key(&home, "moonshotai", key);
            let error = spec(
                "Moonshot",
                "moonshotai",
                "https://example.test",
                &home,
                &env(&home),
            )
            .err()
            .expect("expected an error");
            assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_curl_call_has_the_balance_limits() {
        let home = temp_home("curl");
        write_key(&home, "moonshotai", "sk-test-key");
        let probe = spec(
            "Moonshot",
            "moonshotai",
            "https://example.test/balance",
            &home,
            &env(&home),
        )
        .unwrap();
        assert_eq!(probe.timeout, Duration::from_secs(12));
        assert_eq!(
            probe.args,
            vec![
                OsString::from("-q"),
                OsString::from("-K"),
                OsString::from("-")
            ]
        );
        let ProbeInput::Bytes(bytes) = &probe.input else {
            panic!("curl config must be on stdin");
        };
        let config = String::from_utf8_lossy(bytes);
        assert!(config.contains("max-time = 10"), "{config}");
        assert!(config.contains("proto = \"=https\""), "{config}");
        assert!(config.contains("max-redirs = 0"), "{config}");
        assert!(
            config.contains("Authorization: Bearer sk-test-key"),
            "{config}"
        );
        assert!(!probe
            .env
            .iter()
            .any(|(_, value)| value.to_string_lossy().contains("sk-test-key")));
        let _ = std::fs::remove_dir_all(&home);
    }
}
