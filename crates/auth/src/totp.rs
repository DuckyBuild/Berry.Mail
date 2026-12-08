//! Six-digit authenticator codes with 30-second steps (RFC 6238).
use data_encoding::BASE32_NOPAD;
use rand_core::{OsRng, RngCore};
use ring::hmac;
use subtle::ConstantTimeEq;

pub fn generate_secret() -> String {
    let mut key = [0; 20];
    OsRng.fill_bytes(&mut key);
    BASE32_NOPAD.encode(&key)
}

/// Returns the newest matching counter. Persist it atomically with the operation it authorizes.
pub fn verify(secret: &str, code: &str, now: u64, last: Option<i64>) -> Option<i64> {
    if secret.len() != 32 || code.len() != 6 || !code.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let key = hmac::Key::new(
        hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        &BASE32_NOPAD.decode(secret.as_bytes()).ok()?,
    );
    let step = i64::try_from(now / 30).ok()?;
    let mut matched = None;
    for counter in (step - 1).max(0)..=step + 1 {
        let tag = hmac::sign(&key, &counter.to_be_bytes());
        let bytes = tag.as_ref();
        let offset = usize::from(bytes[19] & 15);
        let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) & 0x7fff_ffff;
        let expected = format!("{:06}", value % 1_000_000);
        if bool::from(code.as_bytes().ct_eq(expected.as_bytes()))
            && last.is_none_or(|previous| counter > previous)
        {
            matched = Some(counter);
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc_vectors_and_replay_window() {
        let secret = BASE32_NOPAD.encode(b"12345678901234567890");
        for (now, code) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1111111111, "050471"),
            (1234567890, "005924"),
            (2000000000, "279037"),
            (20000000000, "353130"),
        ] {
            let step = (now / 30) as i64;
            assert_eq!(verify(&secret, code, now, None), Some(step));
            assert_eq!(verify(&secret, code, now + 30, None), Some(step));
            assert_eq!(verify(&secret, code, now - 30, None), Some(step));
            assert_eq!(verify(&secret, code, now + 60, None), None);
            assert_eq!(verify(&secret, code, now, Some(step)), None);
        }
        assert_eq!(verify(&secret, "１２３", 59, None), None);
        assert_eq!(generate_secret().len(), 32);
    }
}
