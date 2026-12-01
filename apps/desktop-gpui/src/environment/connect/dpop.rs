//! RFC 9449 DPoP proofs (`relay/dpopProof.ts`): one P-256 key per device, whose thumbprint every
//! relay and environment token is bound to. The web keeps a non-extractable WebCrypto key; this
//! client keeps the PKCS#8 key in its private Connect store.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

pub struct Key {
    pair: EcdsaKeyPair,
    x: String,
    y: String,
    thumbprint: String,
    rng: SystemRandom,
}

/// `normalizeDpopHtu`: the URL without its query and fragment.
pub fn normalize_htu(url: &str) -> Option<String> {
    let mut url = url::Url::parse(url).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

fn sha256_b64(data: &[u8]) -> String {
    B64.encode(ring::digest::digest(&ring::digest::SHA256, data).as_ref())
}

impl Key {
    /// A new key and its saved form.
    pub fn generate() -> Option<(Self, String)> {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).ok()?;
        let saved = B64.encode(pkcs8.as_ref());
        Some((Self::from_pkcs8(pkcs8.as_ref())?, saved))
    }

    pub fn from_saved(saved: &str) -> Option<Self> {
        Self::from_pkcs8(&B64.decode(saved).ok()?)
    }

    fn from_pkcs8(pkcs8: &[u8]) -> Option<Self> {
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8, &rng).ok()?;
        let point = pair.public_key().as_ref();
        if point.len() != 65 || point[0] != 4 {
            return None;
        }
        let x = B64.encode(&point[1..33]);
        let y = B64.encode(&point[33..65]);
        // RFC 7638: SHA-256 over the required members in lexicographic order.
        let thumbprint = sha256_b64(format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#).as_bytes());
        Some(Self {
            pair,
            x,
            y,
            thumbprint,
            rng,
        })
    }

    pub fn thumbprint(&self) -> &str {
        &self.thumbprint
    }

    /// `createProof`: a proof for one request; `access_token` binds it to that token (`ath`).
    pub fn proof(&self, method: &str, url: &str, access_token: Option<&str>) -> Option<String> {
        let htu = normalize_htu(url)?;
        let header = serde_json::json!({
            "typ": "dpop+jwt",
            "alg": "ES256",
            "jwk": {"kty": "EC", "crv": "P-256", "x": self.x, "y": self.y},
        });
        let mut payload = serde_json::json!({
            "htm": method.to_uppercase(),
            "htu": htu,
            "jti": uuid::Uuid::new_v4().to_string(),
            "iat": crate::auth::now_ms() / 1_000,
        });
        if let Some(token) = access_token.filter(|t| !t.is_empty()) {
            payload["ath"] = sha256_b64(token.as_bytes()).into();
        }
        let input = format!(
            "{}.{}",
            B64.encode(header.to_string()),
            B64.encode(payload.to_string())
        );
        let signature = self.pair.sign(&self.rng, input.as_bytes()).ok()?;
        Some(format!("{input}.{}", B64.encode(signature.as_ref())))
    }
}

const PAIRING_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const BASE64URL_ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `connectDeviceVerificationCode`: the code a device shows while the host decides whether to
/// trust its key.
pub fn verification_code(thumbprint: &str) -> String {
    let code: String = thumbprint
        .chars()
        .take(8)
        .map(|c| {
            let value = BASE64URL_ALPHABET.find(c).unwrap_or(0);
            PAIRING_CODE_ALPHABET[value % PAIRING_CODE_ALPHABET.len()] as char
        })
        .collect();
    let split = code.len().min(4);
    format!("{}-{}", &code[..split], &code[split..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    fn decode(segment: &str) -> serde_json::Value {
        serde_json::from_slice(&B64.decode(segment).unwrap()).unwrap()
    }

    #[test]
    fn proofs_verify_with_htu_normalized_and_ath_bound() {
        let (key, saved) = Key::generate().unwrap();
        let url = "https://relay.example.test/v1/environments/env-1/connect?debug=1#ignored";
        let proof = key.proof("post", url, Some("relay-access-token")).unwrap();
        let parts: Vec<&str> = proof.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header = decode(parts[0]);
        let payload = decode(parts[1]);
        assert_eq!(header["typ"], "dpop+jwt");
        assert_eq!(header["alg"], "ES256");
        assert_eq!(payload["htm"], "POST");
        assert_eq!(payload["htu"], "https://relay.example.test/v1/environments/env-1/connect");
        assert_eq!(payload["ath"], sha256_b64(b"relay-access-token"));
        let x = B64.decode(header["jwk"]["x"].as_str().unwrap()).unwrap();
        let y = B64.decode(header["jwk"]["y"].as_str().unwrap()).unwrap();
        let mut point = vec![4u8];
        point.extend(x);
        point.extend(y);
        let signature = B64.decode(parts[2]).unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .expect("the relay's verifier accepts the proof");
        assert_eq!(Key::from_saved(&saved).unwrap().thumbprint(), key.thumbprint());
        assert_eq!(key.thumbprint().len(), 43);
    }

    #[test]
    fn an_unparseable_url_is_refused_before_signing() {
        let (key, _) = Key::generate().unwrap();
        assert!(key.proof("GET", "not a url", None).is_none());
        let proof = key.proof("GET", "https://box.example.com/ws", None).unwrap();
        assert!(decode(proof.split('.').nth(1).unwrap()).get("ath").is_none());
    }

    #[test]
    fn verification_codes_read_like_pairing_codes() {
        assert_eq!(verification_code("AAAAAAAAxyz"), "2222-2222");
        let code = verification_code("K7qM-2xFdrest");
        assert_eq!(code.len(), 9);
        assert!(code.chars().all(|c| c == '-' || PAIRING_CODE_ALPHABET.contains(&(c as u8))));
    }
}
