//! Signed, expiring links for downloads and icons. Package Center cannot send
//! credentials, so links carry an HMAC instead; they cannot be guessed or
//! reused after they expire.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const KEY_BYTES: usize = 32;

pub struct Signer {
    key: Vec<u8>,
}

impl Signer {
    #[cfg(test)]
    pub fn from_key(key: Vec<u8>) -> Self {
        Self { key }
    }

    /// A key for this run only. Links become invalid with the next start.
    pub fn random() -> std::io::Result<Self> {
        let mut key = vec![0u8; KEY_BYTES];
        getrandom::fill(&mut key).map_err(std::io::Error::other)?;
        Ok(Self { key })
    }

    pub fn from_hex(text: &str) -> std::io::Result<Self> {
        let key = hex::decode(text.trim()).map_err(std::io::Error::other)?;
        if key.len() < KEY_BYTES {
            return Err(std::io::Error::other("signing key is too short"));
        }
        Ok(Self { key })
    }

    /// Reads the key file, or creates it with a new random key (mode 0600).
    pub fn load_or_create(path: &Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let key = hex::decode(text.trim()).map_err(std::io::Error::other)?;
                if key.len() < KEY_BYTES {
                    return Err(std::io::Error::other("signing key is too short"));
                }
                Ok(Self { key })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut key = vec![0u8; KEY_BYTES];
                getrandom::fill(&mut key).map_err(std::io::Error::other)?;
                write_private(path, hex::encode(&key).as_bytes())?;
                Ok(Self { key })
            }
            Err(error) => Err(error),
        }
    }

    fn mac(&self, parts: &[&str], expires: u64) -> HmacSha256 {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("HMAC accepts any key length");
        for part in parts {
            mac.update(part.as_bytes());
            mac.update(&[0]);
        }
        mac.update(&expires.to_be_bytes());
        mac
    }

    pub fn sign(&self, parts: &[&str], expires: u64) -> String {
        URL_SAFE_NO_PAD.encode(self.mac(parts, expires).finalize().into_bytes())
    }

    /// Checks the signature in constant time and that the link has not expired.
    pub fn verify(&self, parts: &[&str], expires: u64, signature: &str) -> bool {
        if expires < now() {
            return false;
        }
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(signature) else {
            return false;
        };
        self.mac(parts, expires).verify_slice(&bytes).is_ok()
    }
}

/// For links that have to stay the same for good.
pub const NEVER: u64 = u64::MAX;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Expiry `ttl` from now, rounded up to the next full hour so links stay the
/// same for an hour and responses can be cached.
pub fn expiry(ttl: Duration) -> u64 {
    let at = now() + ttl.as_secs().max(3600);
    at.div_ceil(3600) * 3600
}

/// Compares two secrets without leaking their content through timing.
pub fn secrets_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Generates a random secret for a feed path or webhook (43 URL-safe characters).
pub fn random_secret() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Verifies a webhook body against `X-Forgejo-Signature`, `X-Gitea-Signature`
/// (hex) or `X-Hub-Signature-256` (`sha256=` + hex).
pub fn verify_webhook(secret: &str, body: &[u8], signature: &str) -> bool {
    let hex_signature = signature.strip_prefix("sha256=").unwrap_or(signature);
    let Ok(expected) = hex::decode(hex_signature.trim()) else {
        return false;
    };
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_verify_and_expire() {
        let signer = Signer::from_key(vec![7; 32]);
        let exp = now() + 100;
        let sig = signer.sign(&["dl", "feed", "asset"], exp);
        assert!(signer.verify(&["dl", "feed", "asset"], exp, &sig));
        assert!(!signer.verify(&["dl", "feed", "other"], exp, &sig));
        assert!(!signer.verify(&["dl", "feed", "asset"], exp + 1, &sig));
        let old = now() - 1;
        let sig = signer.sign(&["dl"], old);
        assert!(!signer.verify(&["dl"], old, &sig));
        assert!(!signer.verify(&["dl"], exp, "not base64 !!"));
    }

    #[test]
    fn key_file_is_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let a = Signer::load_or_create(&path).unwrap();
        let b = Signer::load_or_create(&path).unwrap();
        assert_eq!(a.key, b.key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn webhook_signatures() {
        let mut mac = HmacSha256::new_from_slice(b"s3cret").unwrap();
        mac.update(b"{}");
        let hex_sig = hex::encode(mac.finalize().into_bytes());
        assert!(verify_webhook("s3cret", b"{}", &hex_sig));
        assert!(verify_webhook(
            "s3cret",
            b"{}",
            &format!("sha256={hex_sig}")
        ));
        assert!(!verify_webhook("other", b"{}", &hex_sig));
        assert!(!verify_webhook("s3cret", b"{ }", &hex_sig));
    }

    #[test]
    fn compares_secrets() {
        assert!(secrets_equal("abc", "abc"));
        assert!(!secrets_equal("abc", "abd"));
        assert!(!secrets_equal("abc", "abcd"));
    }

    #[test]
    fn expiry_is_rounded_to_hours() {
        let e = expiry(Duration::from_secs(10));
        assert_eq!(e % 3600, 0);
        assert!(e >= now() + 3600);
    }
}
