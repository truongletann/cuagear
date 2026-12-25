use ed25519_compact::{PublicKey, Signature};

pub const REPO: &str = "truongletann/cuagear";

/// Khóa công khai Ed25519 (mặc định all-zero cho tới khi tạo khóa phát hành thật).
const PUBLIC_KEY: [u8; 32] = [0u8; 32];

pub fn has_configured_key() -> bool {
    PUBLIC_KEY.iter().any(|&b| b != 0)
}

pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().strip_prefix('v').unwrap_or(s.trim());
    let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn tag_from_location(location: &str) -> Option<&str> {
    let tag = location.trim().rsplit_once("/releases/tag/")?.1;
    parse_version(tag).map(|_| tag)
}

pub fn verify_with(key: &[u8; 32], data: &[u8], sig: &[u8]) -> bool {
    if key.iter().all(|&b| b == 0) {
        return false;
    }
    let (Ok(pk), Ok(sig)) = (PublicKey::from_slice(key), Signature::from_slice(sig)) else {
        return false;
    };
    pk.verify(data, &sig).is_ok()
}

pub fn verify(data: &[u8], sig: &[u8]) -> bool {
    verify_with(&PUBLIC_KEY, data, sig)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    #[test]
    fn parses_and_compares_semver_and_location_tag() {
        assert_eq!(parse_version("v0.1.4"), Some((0, 1, 4)));
        assert_eq!(parse_version("1.10.0"), Some((1, 10, 0)));
        assert_eq!(parse_version("v0.1"), None);
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert_eq!(
            tag_from_location("https://github.com/truongletann/cuagear/releases/tag/v0.2.0"),
            Some("v0.2.0")
        );
        assert_eq!(
            tag_from_location("https://github.com/truongletann/cuagear/releases"),
            None
        );
    }

    #[test]
    fn verifies_ed25519_and_rejects_unconfigured_or_tampered() {
        assert!(!has_configured_key());
        let kp = KeyPair::from_seed(Seed::new([9u8; 32]));
        let mut pk = [0u8; 32];
        pk.copy_from_slice(kp.pk.as_ref());
        let data = b"cuagear.exe payload";
        let sig = kp.sk.sign(data, None);

        assert!(verify_with(&pk, data, sig.as_ref()));
        assert!(!verify_with(&pk, b"cuagear.exe payloaD", sig.as_ref()));
        assert!(!verify_with(&pk, data, &sig.as_ref()[..10]));
        assert!(!verify_with(&[0u8; 32], data, sig.as_ref()));
        assert!(!verify(data, sig.as_ref()));
    }
}
