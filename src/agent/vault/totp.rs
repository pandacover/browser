//! Six-digit codes from an authenticator setup key (RFC 6238: HMAC-SHA-1, 30 seconds, 6 digits),
//! computed here so the key never leaves the browser. SHA-1 and HMAC are written out (a few
//! dozen lines) rather than pulled in as another crate.

use zeroize::Zeroizing;

/// The code for `key` at Unix time `t`, `digits` long.
pub fn code(key: &[u8], t: u64, digits: u32) -> Zeroizing<String> {
    let counter = (t / 30).to_be_bytes();
    let mac = hmac_sha1(key, &counter);
    let at = (mac[19] & 0x0f) as usize;
    let bin = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]);
    let n = bin % 10u32.pow(digits);
    Zeroizing::new(format!("{n:0width$}", width = digits as usize))
}

/// A setup key as people paste it: base32 ("JBSW Y3DP EHPK 3PXP", any case, spaces or dashes,
/// padding optional), or an `otpauth://totp/…?secret=…` link. Links that ask for anything but
/// the defaults (SHA-1, 6 digits, 30 seconds) are refused: the codes would be wrong.
pub fn parse_key(input: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let s = input.trim();
    let secret = if s.to_ascii_lowercase().starts_with("otpauth://") {
        let query = s.split_once('?').map(|(_, q)| q).unwrap_or_default();
        let mut secret = None;
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match (k.to_ascii_lowercase().as_str(), v.to_ascii_uppercase().as_str()) {
                ("secret", _) => secret = Some(v.to_string()),
                ("algorithm", "SHA1") | ("digits", "6") | ("period", "30") => {}
                ("algorithm" | "digits" | "period", _) => {
                    return Err("That setup key asks for codes of another kind; only standard 6-digit codes work here.".into());
                }
                _ => {}
            }
        }
        if !s.to_ascii_lowercase().starts_with("otpauth://totp/") {
            return Err("Only time-based codes (otpauth://totp) work here.".into());
        }
        Zeroizing::new(secret.ok_or("That link has no secret in it.")?)
    } else {
        Zeroizing::new(s.to_string())
    };
    let key = base32(&secret.replace("%3D", "=")).ok_or("That isn't a setup key. It's letters A–Z and digits 2–7.")?;
    if key.len() < 10 {
        return Err("That setup key is too short.".into());
    }
    Ok(key)
}

fn base32(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::new());
    let (mut buf, mut bits) = (0u64, 0u32);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()) {
        if c == '=' {
            continue;
        }
        let v = match c {
            'A'..='Z' => c as u64 - 'A' as u64,
            '2'..='7' => c as u64 - '2' as u64 + 26,
            _ => return None,
        };
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Zeroizing::new(Vec::with_capacity(64 + msg.len()));
    inner.extend(k.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(msg);
    let mut outer = Zeroizing::new(Vec::with_capacity(84));
    outer.extend(k.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&sha1(&inner));
    sha1(&outer)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = Zeroizing::new(data.to_vec());
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha1_and_hmac_match_their_test_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(hex(&sha1(&vec![b'a'; 1_000_000])), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
        // RFC 2202, cases 1, 2 and 6 (a key longer than a block).
        assert_eq!(hex(&hmac_sha1(&[0x0b; 20], b"Hi There")), "b617318655057264e28bc0b6fb378c8ef146be00");
        assert_eq!(hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
        assert_eq!(hex(&hmac_sha1(&[0xaa; 80], b"Test Using Larger Than Block-Size Key - Hash Key First")), "aa4ae5e15272d00e95705637ce8a3b55ed402112");
    }

    #[test]
    fn codes_match_rfc_6238() {
        // Appendix B, SHA-1: the key is the ASCII "12345678901234567890", 8 digits.
        let key = b"12345678901234567890";
        for (t, want) in [(59, "94287082"), (1111111109, "07081804"), (1111111111, "14050471"), (1234567890, "89005924"), (2000000000, "69279037"), (20000000000, "65353130")] {
            assert_eq!(code(key, t, 8).as_str(), want, "t={t}");
            // Six digits are the last six.
            assert_eq!(code(key, t, 6).as_str(), &want[2..], "t={t}");
        }
        // Each code lasts 30 seconds.
        assert_eq!(code(key, 60, 6), code(key, 89, 6));
        assert_ne!(code(key, 89, 6), code(key, 90, 6));
    }

    #[test]
    fn setup_keys_as_people_paste_them() {
        // "12345678901234567890" in base32.
        let want = b"12345678901234567890".to_vec();
        for k in ["GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", "gezd gnbv gy3t qojq gezd gnbv gy3t qojq", "GEZD-GNBV-GY3T-QOJQ-GEZD-GNBV-GY3T-QOJQ", " GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ==== "] {
            assert_eq!(*parse_key(k).unwrap(), want, "{k}");
        }
        let link = "otpauth://totp/GitHub:octo-me?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=GitHub";
        assert_eq!(*parse_key(link).unwrap(), want);
        assert_eq!(*parse_key(&format!("{link}&algorithm=SHA1&digits=6&period=30")).unwrap(), want);
        assert!(parse_key(&format!("{link}&digits=8")).unwrap_err().contains("another kind"));
        assert!(parse_key(&format!("{link}&algorithm=SHA256")).unwrap_err().contains("another kind"));
        assert!(parse_key("otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&counter=1").unwrap_err().contains("time-based"));
        assert!(parse_key("otpauth://totp/x?issuer=y").unwrap_err().contains("no secret"));
        assert!(parse_key("GEZDGNBVGY3TQOJ1").unwrap_err().contains("isn't a setup key"));
        assert!(parse_key("hello!").is_err());
        assert!(parse_key("").is_err());
        assert!(parse_key("GEZDGNBV").unwrap_err().contains("too short"));
    }
}
