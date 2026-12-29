//! Six-digit codes from authenticator apps (TOTP, RFC 6238).
//!
//! Most apps want `TwoFactor` from the `chyabrung` crate, which also stores
//! the secret and handles recovery codes. In tests, [`code`] gives the code
//! an authenticator app would show.

use crate::crypto::constant_time_eq;
use chyabrung_core::{Error, Result};
use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use qrcodegen::{QrCode, QrCodeEcc};
use rand::RngCore;
use sha1::Sha1;

/// Seconds each code is shown for.
const PERIOD: i64 = 30;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// A new random secret (160 bits), as the base32 text people can type.
pub fn secret() -> String {
    let mut bytes = [0u8; 20];
    rand::thread_rng().fill_bytes(&mut bytes);
    base32(&bytes)
}

/// The code an authenticator app shows for `secret` now.
pub fn code(secret: &str) -> Result<String> {
    code_at(secret, current_step())
}

/// Check a code, allowing for a clock that is 30 seconds off. Returns the
/// time step the code belongs to; remember it and pass it as `last_step`
/// next time, so a code works only once.
pub fn verify(secret: &str, code: &str, last_step: i64) -> Result<Option<i64>> {
    let now = current_step();
    let mut found = None;
    for step in [now - 1, now, now + 1] {
        if constant_time_eq(&code_at(secret, step)?, code) && step > last_step {
            found = Some(step);
        }
    }
    Ok(found)
}

/// The `otpauth://` address authenticator apps read from a QR code.
pub fn url(app: &str, account: &str, secret: &str) -> String {
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    // A `:` separates the two names, so neither may contain one.
    let (app, account) = (enc(&app.replace(':', " ")), enc(&account.replace(':', " ")));
    format!("otpauth://totp/{app}:{account}?secret={secret}&issuer={app}")
}

/// A QR code as an SVG image.
pub fn qr_svg(text: &str) -> Result<String> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).map_err(|_| Error::internal("Too much text for a QR code"))?;
    let size = qr.size();
    let mut path = String::new();
    for y in 0..size {
        for x in (0..size).filter(|&x| qr.get_module(x, y)) {
            path.push_str(&format!("M{} {}h1v1h-1z", x + 4, y + 4));
        }
    }
    let side = size + 8;
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {side} {side}\" shape-rendering=\"crispEdges\">\
         <path fill=\"#fff\" d=\"M0 0h{side}v{side}H0z\"/><path d=\"{path}\"/></svg>"
    ))
}

fn current_step() -> i64 {
    chyabrung_core::clock::now_ms() / 1000 / PERIOD
}

fn code_at(secret: &str, step: i64) -> Result<String> {
    let key = unbase32(secret).ok_or_else(|| Error::internal("Invalid two-factor secret"))?;
    let mut mac = Hmac::<Sha1>::new_from_slice(&key).map_err(|_| Error::internal("Invalid two-factor secret"))?;
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash[19] & 15);
    let n = u32::from_be_bytes([hash[at] & 0x7f, hash[at + 1], hash[at + 2], hash[at + 3]]);
    Ok(format!("{:06}", n % 1_000_000))
}

/// Base32 without padding (RFC 4648).
pub(crate) fn base32(bytes: &[u8]) -> String {
    let (mut out, mut buffer, mut bits) = (String::new(), 0u32, 0);
    for &b in bytes {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(buffer >> bits) as usize & 31] as char);
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[(buffer << (5 - bits)) as usize & 31] as char);
    }
    out
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c.to_ascii_uppercase())?;
        buffer = (buffer << 5) | v as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
        buffer &= (1 << bits) - 1;
    }
    Some(out)
}

/// `count` one-time recovery codes like `k7wqm-4txpa` (50 random bits each).
pub fn recovery_codes(count: usize) -> Vec<String> {
    (0..count)
        .map(|_| {
            let mut bytes = [0u8; 7];
            rand::thread_rng().fill_bytes(&mut bytes);
            let text = base32(&bytes).to_lowercase();
            format!("{}-{}", &text[..5], &text[5..10])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SHA-1 test values of RFC 6238 (last six digits).
    #[test]
    fn matches_the_standard() {
        let secret = base32(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        for (time, expected) in [(59, "287082"), (1111111109, "081804"), (1234567890, "005924"), (20000000000i64, "353130")] {
            assert_eq!(code_at(&secret, time / PERIOD).unwrap(), expected);
        }
    }

    #[test]
    fn a_code_works_once() {
        let s = secret();
        assert_eq!(s.len(), 32);
        let c = code(&s).unwrap();
        let step = verify(&s, &c, 0).unwrap().unwrap();
        assert_eq!(verify(&s, &c, step).unwrap(), None);
        assert_eq!(verify(&s, "nope", 0).unwrap(), None);
    }

    #[test]
    fn base32_roundtrip() {
        for n in 0..20u8 {
            let b: Vec<u8> = (0..n).map(|i| i.wrapping_mul(97)).collect();
            assert_eq!(unbase32(&base32(&b)).unwrap(), b);
        }
        assert!(unbase32("1!").is_none());
    }

    #[test]
    fn qr_and_url() {
        let u = url("My: App", "ann@example.com", "ABC");
        assert_eq!(u, "otpauth://totp/My%20%20App:ann%40example%2Ecom?secret=ABC&issuer=My%20%20App");
        assert!(qr_svg(&u).unwrap().starts_with("<svg"));
        let codes = recovery_codes(8);
        assert!(codes.iter().all(|c| c.len() == 11 && c.as_bytes()[5] == b'-'));
    }
}
