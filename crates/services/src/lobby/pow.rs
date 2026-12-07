//! Proof of work attached to `createLobby` / `joinRoom`.
//!
//! The server contract has two quirks frozen for compatibility: the digest is
//! the SHA-256 of the literal string `"[object Object]"` (upstream hashed a JS
//! array holding the request body) and the endpoint is spelled `challange`.

use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Server-controlled difficulty is bounded so a hostile challenge cannot spin forever.
pub const MAX_DIFFICULTY: usize = 6;
pub const MAX_ITERATIONS: u64 = 50_000_000;
const DEFAULT_DIFFICULTY: i64 = 4;
const HEADER_TARGET: &str = "(body)";
/// What upstream's `[body].join(',')` stringified to.
const BODY_DIGEST_INPUT: &str = "[object Object]";
/// Header value sent when the challenge cannot be solved; the request still goes out.
pub const FAILED_HEADER: &str = "-1";

pub fn sha256_hex(input: &str) -> String {
    hex(&Sha256::digest(input.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Constant digest sent to the challenge endpoint and echoed in the header.
pub fn body_digest() -> String {
    sha256_hex(BODY_DIGEST_INPUT)
}

/// Challenge as served by `/api/challange`, normalised the way JS coerced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub data: String,
    pub nonce: String,
    pub difficulty: i64,
    pub token: String,
}

impl Challenge {
    /// `None` when the payload is not a JSON object.
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let text = |key: &str, fallback: &str| match obj.get(key) {
            Some(v) if is_truthy(v) => js_string(v),
            _ => fallback.to_owned(),
        };
        let difficulty = obj
            .get("difficulty")
            .and_then(js_parse_int)
            .filter(|d| *d >= 1)
            .unwrap_or(DEFAULT_DIFFICULTY);
        Some(Self {
            data: text("data", ""),
            nonce: text("nonce", "0"),
            difficulty,
            token: obj.get("token").map_or_else(|| "undefined".to_owned(), js_string),
        })
    }
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// `parseInt(value, 10)` for the value shapes a JSON payload can carry.
fn js_parse_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)),
        Value::String(s) => {
            let s = s.trim_start();
            let (sign, digits) = match s.strip_prefix('-') {
                Some(rest) => (-1, rest),
                None => (1, s.strip_prefix('+').unwrap_or(s)),
            };
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            digits[..end].parse::<i64>().ok().map(|n| sign * n)
        }
        _ => None,
    }
}

/// Smallest answer such that `sha256(data + answer)` starts with `nonce` (lowercase hex).
/// `None` when the challenge is out of bounds, unsatisfiable or exhausts the budget.
pub fn compute_nonce(challenge: &Challenge) -> Option<u64> {
    let difficulty = usize::try_from(challenge.difficulty).ok()?;
    if !(1..=MAX_DIFFICULTY).contains(&difficulty) || challenge.nonce.chars().count() != difficulty {
        return None;
    }
    // Digests are lowercase hex: any other character can never match, so skip the search.
    let target: Vec<u8> = challenge
        .nonce
        .chars()
        .map(|c| c.to_digit(16).filter(|_| !c.is_ascii_uppercase()).map(|d| d as u8))
        .collect::<Option<_>>()?;

    let base = Sha256::new_with_prefix(challenge.data.as_bytes());
    let mut digits = String::with_capacity(20);
    for answer in 0..MAX_ITERATIONS {
        digits.clear();
        let _ = write!(digits, "{answer}");
        let mut hasher = base.clone();
        hasher.update(digits.as_bytes());
        let digest = hasher.finalize();
        let matches = target.iter().enumerate().all(|(i, want)| {
            let byte = digest[i / 2];
            (if i % 2 == 0 { byte >> 4 } else { byte & 0x0f }) == *want
        });
        if matches {
            return Some(answer);
        }
    }
    None
}

/// Pure counterpart of upstream `verificationHeader` once the challenge is
/// fetched. CPU-bound: run it outside the async runtime.
pub fn verification_header(digest: &str, payload: &Value) -> Option<String> {
    let challenge = Challenge::from_payload(payload)?;
    let answer = compute_nonce(&challenge)?;
    Some(format!(
        "target=\"{HEADER_TARGET}\" digest=\"SHA256{digest}\" token=\"{}\" answer=\"{answer}\"",
        challenge.token
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn challenge(data: &str, nonce: &str, difficulty: i64) -> Challenge {
        Challenge {
            data: data.into(),
            nonce: nonce.into(),
            difficulty,
            token: "t".into(),
        }
    }

    #[test]
    fn digest_is_sha256_of_the_js_stringified_body() {
        assert_eq!(
            body_digest(),
            "b28c94b2195c8ed259f0b415aaee3f39b0b2920a4537611499fa044956917a21"
        );
        assert_eq!(body_digest().len(), 64);
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn computes_nonce_for_difficulties_one_to_three() {
        for (difficulty, planted) in [(1, 7_u64), (2, 42), (3, 1_234)] {
            let nonce = sha256_hex(&format!("abc{planted}"))[..difficulty as usize].to_owned();
            let c = challenge("abc", &nonce, difficulty);
            let answer = compute_nonce(&c).expect("solvable");
            assert!(answer <= planted);
            assert!(sha256_hex(&format!("abc{answer}")).starts_with(&nonce));
        }
    }

    #[test]
    fn refuses_out_of_bounds_challenges() {
        assert_eq!(compute_nonce(&challenge("x", "0000000", 7)), None);
        assert_eq!(compute_nonce(&challenge("x", "abc", 2)), None);
        assert_eq!(compute_nonce(&challenge("x", "ab", 0)), None);
        assert_eq!(compute_nonce(&challenge("x", "AB", 2)), None);
        assert_eq!(compute_nonce(&challenge("x", "zz", 2)), None);
    }

    #[test]
    fn payload_coercions_follow_js() {
        let c = Challenge::from_payload(&json!({"data": "d", "nonce": 12, "difficulty": "2px", "token": 5})).unwrap();
        assert_eq!(
            c,
            Challenge {
                data: "d".into(),
                nonce: "12".into(),
                difficulty: 2,
                token: "5".into()
            }
        );
        let c = Challenge::from_payload(&json!({})).unwrap();
        assert_eq!(
            c,
            Challenge {
                data: String::new(),
                nonce: "0".into(),
                difficulty: 4,
                token: "undefined".into()
            }
        );
        assert!(Challenge::from_payload(&json!("nope")).is_none());
        assert!(Challenge::from_payload(&Value::Null).is_none());
    }

    #[test]
    fn header_has_the_exact_format() {
        let nonce = sha256_hex("d5")[..1].to_owned();
        let payload = json!({"data": "d", "nonce": nonce, "difficulty": 1, "token": "tk"});
        let header = verification_header("DIGEST", &payload).unwrap();
        let answer = compute_nonce(&Challenge::from_payload(&payload).unwrap()).unwrap();
        assert_eq!(
            header,
            format!("target=\"(body)\" digest=\"SHA256DIGEST\" token=\"tk\" answer=\"{answer}\"")
        );
    }

    #[test]
    fn header_is_none_for_invalid_payloads() {
        assert!(verification_header("d", &json!(null)).is_none());
        assert!(verification_header("d", &json!([1, 2])).is_none());
        assert!(verification_header("d", &json!({"nonce": "00000000", "difficulty": 8})).is_none());
        assert!(verification_header("d", &json!({"nonce": "ab", "difficulty": 3})).is_none());
    }
}
