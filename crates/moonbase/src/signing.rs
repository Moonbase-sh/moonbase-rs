//! The public keys a license token's signature is checked against, and the
//! algorithms Moonbase signs license tokens with: RS256, and the post-quantum
//! composites ML-DSA-65-ES384 and ML-DSA-44-ES256.
//!
//! A token whose header names a key in the set (its `kid`) is checked against that
//! key alone, which must be for the header's `alg`. Any other token is checked
//! against every key for its `alg`: tokens issued before tokens named their key
//! carry no `kid`, and the PEM key has none. Keys of a kind or algorithm this
//! version doesn't support are left out, so a key set can gain keys this version
//! doesn't know without breaking it. `tests/vectors/signature-vectors.json`, shared
//! by every Moonbase SDK, holds this to the same rules as the others.

use ml_dsa::{EncodedVerifyingKey, MlDsa44, MlDsa65, MlDsaParams};
use ring::digest;
use ring::signature::{ECDSA_P256_SHA256_ASN1, ECDSA_P384_SHA384_ASN1, EcdsaVerificationAlgorithm, UnparsedPublicKey};
use serde_json::Value;

use crate::crypto::{RsaPublicKey, base64url_decode};
use crate::error::{Error, Result};

/// RSASSA-PKCS1-v1_5 with SHA-256, the algorithm Moonbase has always signed with.
const RS256: &str = "RS256";

/// Whether this version verifies tokens signed with `alg`.
pub(crate) fn is_supported_algorithm(alg: &str) -> bool {
    alg == RS256 || Composite::for_alg(alg).is_some()
}

fn configuration(message: &str) -> Error {
    Error::Configuration(message.to_owned())
}

/// The keys license tokens are checked against: the PEM key, the keys of a JWK Set,
/// or both.
pub(crate) struct SigningKeySet {
    keys: Vec<VerificationKey>,
}

impl SigningKeySet {
    /// `public_key` is an RSA public key as PEM (or base64 DER), as Moonbase has
    /// always given it, and `key_set` a JWK Set, or a single JWK, as JSON. Either may
    /// be blank, but not both, and between them they must hold a key this version
    /// can verify with.
    pub(crate) fn new(public_key: &str, key_set: Option<&str>) -> Result<Self> {
        let key_set = key_set.filter(|json| !json.trim().is_empty());
        let mut keys = Vec::new();
        if !public_key.trim().is_empty() {
            keys.push(VerificationKey { kid: None, kind: KeyKind::Rsa(RsaPublicKey::parse(public_key)?) });
        }
        if let Some(json) = key_set {
            keys.extend(read_key_set(json)?);
        }
        if keys.is_empty() {
            return Err(configuration(match key_set {
                Some(_) => "The key set has no key this version of moonbase can verify with",
                None => "A public key or a key set must be given",
            }));
        }
        Ok(Self { keys })
    }

    /// The `kid`s of the keys in the set this version can verify with, each once, in
    /// the order the set lists them.
    pub(crate) fn key_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        for kid in self.keys.iter().filter_map(|key| key.kid.as_deref()) {
            if !ids.iter().any(|id| id == kid) {
                ids.push(kid.to_owned());
            }
        }
        ids
    }

    /// Whether a key in the set verifies the token's signature. The payload is not
    /// read.
    #[cfg(test)]
    pub(crate) fn verifies(&self, token: &str) -> bool {
        self.check(token) == SignatureCheck::Verified
    }

    /// What the set makes of the token's signature: verified, not verified by any
    /// key it holds, or not a signed token at all. The payload is not read.
    pub(crate) fn check(&self, token: &str) -> SignatureCheck {
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return SignatureCheck::Malformed;
        };
        // Compact JWS segments are base64url without padding. Anything else is
        // refused rather than decoded leniently, as every Moonbase SDK does.
        if ![header, payload, signature].into_iter().all(is_base64url) {
            return SignatureCheck::Malformed;
        }
        let Some((alg, kid)) = read_header(header) else {
            return SignatureCheck::Malformed;
        };
        let Ok(signature) = base64url_decode(signature) else {
            return SignatureCheck::Malformed;
        };
        let signing_input = &token.as_bytes()[..header.len() + 1 + payload.len()];

        // The header's alg is trusted only to choose among the keys the app was given.
        let named = kid.and_then(|kid| self.keys.iter().find(|key| key.kid.as_deref() == Some(kid.as_str())));
        let verified = match named {
            Some(key) => key.alg() == alg && key.verify(signing_input, &signature),
            None => self.keys.iter().filter(|key| key.alg() == alg).any(|key| key.verify(signing_input, &signature)),
        };
        if verified { SignatureCheck::Verified } else { SignatureCheck::NotVerified }
    }
}

/// What a [`SigningKeySet`] makes of a token's signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignatureCheck {
    /// A key in the set verifies it.
    Verified,
    /// A well-formed token no key in the set verifies: none is for its alg and
    /// kid, or the one that is doesn't verify it. A forgery, or a license signed
    /// with a key the app was built without, which only Moonbase can tell apart.
    NotVerified,
    /// Not a compact JWS: a segment that isn't unpadded base64url, or a header that
    /// can't be read.
    Malformed,
}

impl std::fmt::Debug for SigningKeySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.keys).finish()
    }
}

fn is_base64url(segment: &str) -> bool {
    !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The header's `alg`, and its `kid` when it names one.
fn read_header(encoded: &str) -> Option<(String, Option<String>)> {
    let header: Value = serde_json::from_slice(&base64url_decode(encoded).ok()?).ok()?;
    let text = |name: &str| header.get(name).and_then(Value::as_str).map(str::to_owned);
    Some((text("alg")?, text("kid")))
}

fn read_key_set(json: &str) -> Result<Vec<VerificationKey>> {
    let value: Value = serde_json::from_str(json).map_err(|_| configuration("The key set is not valid JSON"))?;
    let entries: Vec<&Value> = match value.get("keys") {
        Some(Value::Array(keys)) if value.is_object() => keys.iter().collect(),
        _ if value.get("kty").is_some_and(Value::is_string) => vec![&value],
        _ => return Err(configuration("The key set must be a JWK Set, with its keys under \"keys\", or a single JWK")),
    };
    Ok(entries.into_iter().filter_map(read_key).collect())
}

/// The key, or `None` when it is of a kind or algorithm this version doesn't verify
/// with, or can't be read: one bad entry must not take the set's other keys down
/// with it.
fn read_key(key: &Value) -> Option<VerificationKey> {
    let text = |name: &str| key.get(name).and_then(Value::as_str);
    if text("use").is_some_and(|key_use| key_use != "sig") {
        return None;
    }
    let decoded =
        |name: &str| text(name).filter(|value| !value.is_empty()).and_then(|value| base64url_decode(value).ok());

    let kind = match (text("kty")?, text("alg")) {
        ("RSA", None | Some(RS256)) => KeyKind::Rsa(RsaPublicKey::from_components(&decoded("n")?, &decoded("e")?)?),
        ("AKP", Some(alg)) => {
            KeyKind::Composite(Box::new(CompositeKey::from_public_key(Composite::for_alg(alg)?, &decoded("pub")?)?))
        }
        _ => return None,
    };
    Some(VerificationKey { kid: text("kid").map(str::to_owned), kind })
}

/// One public key, which verifies signatures of one algorithm.
struct VerificationKey {
    /// `None` for a key given without one, such as the PEM key.
    kid: Option<String>,
    kind: KeyKind,
}

enum KeyKind {
    Rsa(RsaPublicKey),
    Composite(Box<CompositeKey>),
}

impl VerificationKey {
    /// The JWS `alg` the key verifies.
    fn alg(&self) -> &'static str {
        match &self.kind {
            KeyKind::Rsa(_) => RS256,
            KeyKind::Composite(key) => key.composite.alg,
        }
    }

    fn verify(&self, signing_input: &[u8], signature: &[u8]) -> bool {
        match &self.kind {
            KeyKind::Rsa(key) => key.verify_rs256(signing_input, signature),
            KeyKind::Composite(key) => key.verify(signing_input, signature),
        }
    }
}

impl std::fmt::Debug for VerificationKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerificationKey").field("alg", &self.alg()).field("kid", &self.kid).finish()
    }
}

const PREFIX: &[u8] = b"CompositeAlgorithmSignatures2025";

/// An ML-DSA (FIPS 204) and ECDSA composite, as RFC 10073 defines it and
/// draft-ietf-jose-pq-composite-sigs names and encodes it for JOSE. A signature holds
/// only when both halves verify, so it stands as long as either algorithm does. The
/// ML-DSA half goes through RustCrypto's `ml-dsa`, the ECDSA half through `ring`.
struct Composite {
    alg: &'static str,
    /// The composite's label, which is also the ML-DSA context string.
    label: &'static [u8],
    /// The hash of the JWS signing input that goes into the message representative.
    pre_hash: &'static digest::Algorithm,
    ml_dsa_public_key_length: usize,
    ml_dsa_signature_length: usize,
    ml_dsa_key: fn(&[u8]) -> Option<MlDsaKey>,
    ecdsa: &'static EcdsaVerificationAlgorithm,
    /// An uncompressed point: `0x04 || x || y`.
    ecdsa_point_length: usize,
}

/// ML-DSA-44 with ECDSA P-256 and SHA-256: RFC 10073's MLDSA44-ECDSA-P256-SHA256.
static ML_DSA_44_ES256: Composite = Composite {
    alg: "ML-DSA-44-ES256",
    label: b"COMPSIG-MLDSA44-ECDSA-P256-SHA256",
    pre_hash: &digest::SHA256,
    ml_dsa_public_key_length: 1312,
    ml_dsa_signature_length: 2420,
    ml_dsa_key: |bytes| ml_dsa_key::<MlDsa44>(bytes).map(MlDsaKey::MlDsa44),
    ecdsa: &ECDSA_P256_SHA256_ASN1,
    ecdsa_point_length: 1 + 2 * 32,
};

/// ML-DSA-65 with ECDSA P-384 and SHA-384, pre-hashed with SHA-512: RFC 10073's
/// MLDSA65-ECDSA-P384-SHA512.
static ML_DSA_65_ES384: Composite = Composite {
    alg: "ML-DSA-65-ES384",
    label: b"COMPSIG-MLDSA65-ECDSA-P384-SHA512",
    pre_hash: &digest::SHA512,
    ml_dsa_public_key_length: 1952,
    ml_dsa_signature_length: 3309,
    ml_dsa_key: |bytes| ml_dsa_key::<MlDsa65>(bytes).map(MlDsaKey::MlDsa65),
    ecdsa: &ECDSA_P384_SHA384_ASN1,
    ecdsa_point_length: 1 + 2 * 48,
};

impl Composite {
    fn for_alg(alg: &str) -> Option<&'static Self> {
        [&ML_DSA_44_ES256, &ML_DSA_65_ES384].into_iter().find(|composite| composite.alg == alg)
    }

    /// `M' = Prefix || Label || len(ctx) || ctx || PH(M)` from RFC 10073, with the
    /// empty context JOSE always uses.
    fn message_representative(&self, signing_input: &[u8]) -> Vec<u8> {
        let digest = digest::digest(self.pre_hash, signing_input);
        [PREFIX, self.label, &[0], digest.as_ref()].concat()
    }
}

/// A key verifying one composite.
struct CompositeKey {
    composite: &'static Composite,
    ml_dsa: MlDsaKey,
    ecdsa_point: Vec<u8>,
}

impl CompositeKey {
    /// The key from its JOSE encoding: the ML-DSA public key followed by the ECDSA
    /// point, uncompressed. `None` when it is not one.
    fn from_public_key(composite: &'static Composite, bytes: &[u8]) -> Option<Self> {
        let split = composite.ml_dsa_public_key_length;
        if bytes.len() != split + composite.ecdsa_point_length || bytes[split] != 0x04 {
            return None;
        }
        let (ml_dsa, point) = bytes.split_at(split);
        Some(Self { composite, ml_dsa: (composite.ml_dsa_key)(ml_dsa)?, ecdsa_point: point.to_vec() })
    }

    /// The signature is the ML-DSA signature followed by the DER ECDSA one, both over
    /// the message representative M'. ML-DSA signs it with the label as its context
    /// string; ECDSA with the composite's hash, which `ring` checks for minimal DER
    /// with nothing after it.
    fn verify(&self, signing_input: &[u8], signature: &[u8]) -> bool {
        let composite = self.composite;
        if signature.len() <= composite.ml_dsa_signature_length {
            return false;
        }
        let (ml_dsa_signature, ecdsa_signature) = signature.split_at(composite.ml_dsa_signature_length);
        let message = composite.message_representative(signing_input);

        let ml_dsa_valid = self.ml_dsa.verify(&message, composite.label, ml_dsa_signature);
        let ecdsa_valid =
            UnparsedPublicKey::new(composite.ecdsa, &self.ecdsa_point).verify(&message, ecdsa_signature).is_ok();
        ml_dsa_valid & ecdsa_valid
    }
}

/// The ML-DSA half of a composite key, decoded once so its matrix is computed once.
enum MlDsaKey {
    MlDsa44(ml_dsa::VerifyingKey<MlDsa44>),
    MlDsa65(ml_dsa::VerifyingKey<MlDsa65>),
}

impl MlDsaKey {
    fn verify(&self, message: &[u8], context: &[u8], signature: &[u8]) -> bool {
        match self {
            Self::MlDsa44(key) => verify_ml_dsa(key, message, context, signature),
            Self::MlDsa65(key) => verify_ml_dsa(key, message, context, signature),
        }
    }
}

fn ml_dsa_key<P: MlDsaParams>(bytes: &[u8]) -> Option<ml_dsa::VerifyingKey<P>> {
    Some(ml_dsa::VerifyingKey::decode(&EncodedVerifyingKey::<P>::try_from(bytes).ok()?))
}

fn verify_ml_dsa<P: MlDsaParams>(
    key: &ml_dsa::VerifyingKey<P>,
    message: &[u8],
    context: &[u8],
    signature: &[u8],
) -> bool {
    ml_dsa::Signature::<P>::try_from(signature)
        .is_ok_and(|signature| key.verify_with_context(message, context, &signature))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/vectors/signature-vectors.json")).expect("the vector file is JSON")
    }

    fn vector_key_set() -> SigningKeySet {
        SigningKeySet::new("", Some(&vectors()["keySet"].to_string())).expect("the vector key set loads")
    }

    fn vector_key(kid: &str) -> Value {
        vectors()["keySet"]["keys"].as_array().unwrap().iter().find(|key| key["kid"] == kid).unwrap().clone()
    }

    fn key_set(keys: Value) -> Result<SigningKeySet> {
        SigningKeySet::new("", Some(&keys.to_string()))
    }

    /// The vector token by its description.
    fn vector_token(description: &str) -> String {
        vectors()["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["description"] == description)
            .unwrap_or_else(|| panic!("no vector {description:?}"))["token"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn agrees_with_every_signature_vector() {
        let vectors = vectors();
        assert_eq!(vectors["version"], 1, "a new version of the vector file may hold new rules");

        let keys = vector_key_set();
        let supported: Vec<String> = serde_json::from_value(vectors["supportedKeyIds"].clone()).unwrap();
        assert_eq!(keys.key_ids(), supported);

        let cases = vectors["cases"].as_array().unwrap();
        assert!(cases.len() >= 35);
        for case in cases {
            let description = case["description"].as_str().unwrap();
            let token = case["token"].as_str().unwrap();
            let valid = case["valid"].as_bool().unwrap();
            assert_eq!(keys.verifies(token), valid, "{description}");
        }
    }

    /// RFC 10073's own test signatures, over a plain message rather than a token, so
    /// every SDK agrees with the RFC as well as with each other.
    #[test]
    fn agrees_with_the_rfc_test_signatures_in_the_vectors() {
        let vectors = vectors();
        let raw = vectors["rawSignatures"].as_array().expect("the vector file has rawSignatures");
        for composite in [&ML_DSA_44_ES256, &ML_DSA_65_ES384] {
            assert!(raw.iter().any(|vector| vector["alg"] == composite.alg), "no raw signature for {}", composite.alg);
        }
        let bytes = |vector: &Value, field: &str| base64url_decode(vector[field].as_str().unwrap()).unwrap();
        for vector in raw {
            let description = vector["description"].as_str().unwrap();
            let composite = Composite::for_alg(vector["alg"].as_str().unwrap()).expect(description);
            let key = CompositeKey::from_public_key(composite, &bytes(vector, "pub")).expect(description);
            let valid = key.verify(&bytes(vector, "message"), &bytes(vector, "signature"));
            assert_eq!(valid, vector["valid"].as_bool().unwrap(), "{description}");
        }
    }

    #[test]
    fn a_hybrid_signature_needs_both_halves() {
        let keys = vector_key_set();
        let token = vector_token("ML-DSA-44-ES256, naming its key");
        assert!(keys.verifies(&token));

        let (signing_input, signature) = token.rsplit_once('.').unwrap();
        let signature = base64url_decode(signature).unwrap();
        let with_signature = |signature: &[u8]| {
            format!(
                "{signing_input}.{}",
                base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, signature)
            )
        };
        let flipped = |index: usize| {
            let mut signature = signature.clone();
            signature[index] ^= 0x01;
            with_signature(&signature)
        };

        // The first and last bytes of the ML-DSA half, and the last byte of the
        // ECDSA half (inside s, so the DER stays well formed).
        for index in [0, ML_DSA_44_ES256.ml_dsa_signature_length - 1, signature.len() - 1] {
            assert!(!keys.verifies(&flipped(index)), "byte {index} flipped");
        }
        // One half alone.
        assert!(!keys.verifies(&with_signature(&signature[..ML_DSA_44_ES256.ml_dsa_signature_length])));
        assert!(!keys.verifies(&with_signature(&signature[ML_DSA_44_ES256.ml_dsa_signature_length..])));
        // Each half from a signature of another token.
        let other = vector_token("ML-DSA-44-ES256, naming no key");
        let other = base64url_decode(other.rsplit_once('.').unwrap().1).unwrap();
        let spliced = |ml_dsa: &[u8], ecdsa: &[u8]| with_signature(&[ml_dsa, ecdsa].concat());
        assert!(!keys.verifies(&spliced(
            &other[..ML_DSA_44_ES256.ml_dsa_signature_length],
            &signature[ML_DSA_44_ES256.ml_dsa_signature_length..]
        )));
        assert!(!keys.verifies(&spliced(
            &signature[..ML_DSA_44_ES256.ml_dsa_signature_length],
            &other[ML_DSA_44_ES256.ml_dsa_signature_length..]
        )));
    }

    #[test]
    fn the_message_representative_is_the_one_the_draft_signs() {
        // The message representative of the example in draft-ietf-jose-pq-composite-sigs-07,
        // appendix A.1, which the other SDKs check their ML-DSA against too.
        let expected = base64url_decode(
            "Q29tcG9zaXRlQWxnb3JpdGhtU2lnbmF0dXJlczIwMjVDT01QU0lHLU1MRFNBNDQtRUNEU0EtUDI1Ni1TSEEyNTYAupZwiCuDFbTF\
             g-r66weeBIj8VXq6I5ul-fVi_qY_7lI",
        )
        .unwrap();
        let token = vector_token(
            "the example in draft-ietf-jose-pq-composite-sigs-07, appendix A.1, whose payload is not JSON",
        );
        let (signing_input, _) = token.rsplit_once('.').unwrap();
        assert_eq!(ML_DSA_44_ES256.message_representative(signing_input.as_bytes()), expected);
    }

    #[test]
    fn a_single_jwk_is_a_key_set_of_one() {
        let rsa = vector_key("lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ");
        let keys = key_set(rsa).unwrap();
        assert_eq!(keys.key_ids(), ["lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ"]);
        assert!(keys.verifies(&vector_token("RS256, naming its key")));
        assert!(!keys.verifies(&vector_token("ML-DSA-44-ES256, naming its key")));
    }

    #[test]
    fn keys_this_version_cannot_use_are_left_out() {
        let rsa = vector_key("lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ");
        let hybrid = vector_key("bJ8aA7ZIsHYNGb4GVaIxupyHLmFNuU1jThxqAXK0Sio");
        let changed = |key: &Value, field: &str, value: Value| {
            let mut key = key.clone();
            key[field] = value;
            key
        };
        let short_pub = {
            let bytes = base64url_decode(hybrid["pub"].as_str().unwrap()).unwrap();
            base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &bytes[..bytes.len() - 1])
        };
        let compressed_point = {
            let mut bytes = base64url_decode(hybrid["pub"].as_str().unwrap()).unwrap();
            bytes[ML_DSA_44_ES256.ml_dsa_public_key_length] = 0x02;
            base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &bytes)
        };
        let unusable = [
            ("for encryption", changed(&rsa, "use", json!("enc"))),
            ("for another algorithm", changed(&rsa, "alg", json!("RS512"))),
            ("of an unknown kind", changed(&rsa, "kty", json!("EC"))),
            ("with no kind", changed(&rsa, "kty", json!(null))),
            ("with an empty modulus", changed(&rsa, "n", json!(""))),
            ("with a modulus that isn't base64url", changed(&rsa, "n", json!("not base64url!"))),
            ("with no exponent", changed(&rsa, "e", json!(null))),
            ("AKP for plain ML-DSA-44", changed(&hybrid, "alg", json!("ML-DSA-44"))),
            ("AKP with no alg", changed(&hybrid, "alg", json!(null))),
            ("AKP one byte short", changed(&hybrid, "pub", json!(short_pub))),
            ("AKP with a compressed point", changed(&hybrid, "pub", json!(compressed_point))),
            ("not an object", json!("RSA")),
        ];
        for (what, key) in unusable {
            let keys = key_set(json!({"keys": [key, rsa]})).unwrap_or_else(|error| panic!("{what}: {error}"));
            assert_eq!(keys.key_ids(), ["lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ"], "{what}");
            assert!(keys.verifies(&vector_token("RS256, naming its key")), "{what}");
        }
        // An RSA key without an alg is for RS256; one without a use, for signing.
        let mut bare = rsa.clone();
        bare.as_object_mut().unwrap().retain(|name, _| ["kty", "kid", "n", "e"].contains(&name.as_str()));
        assert!(key_set(json!({"keys": [bare]})).unwrap().verifies(&vector_token("RS256, naming its key")));
    }

    #[test]
    fn a_key_set_has_to_be_one_and_hold_a_usable_key() {
        let message = |result: Result<SigningKeySet>| match result {
            Err(Error::Configuration(message)) => message,
            other => panic!("expected a configuration error, got {other:?}"),
        };
        assert_eq!(message(SigningKeySet::new("", Some("{not json"))), "The key set is not valid JSON");
        for shape in [json!([]), json!({"keys": {}}), json!({"kid": "a"}), json!("keys")] {
            assert!(message(key_set(shape)).contains("must be a JWK Set"));
        }
        let unknown = json!({"keys": [vector_key("unsupported-ed25519"), vector_key("unsupported-ml-dsa-44")]});
        assert!(message(key_set(unknown.clone())).contains("no key this version of moonbase can verify with"));
        assert!(message(key_set(json!({"keys": []}))).contains("no key this version"));
        assert_eq!(message(SigningKeySet::new(" \n", Some("  "))), "A public key or a key set must be given");
        assert_eq!(message(SigningKeySet::new("", None)), "A public key or a key set must be given");
        // Beside a PEM key, a set with nothing usable in it costs nothing.
        let pem = "-----BEGIN RSA PUBLIC KEY-----\nMIIBCgKCAQEAutOqeUiPMgYjAwQ53CyKhJSqojr2bejce0CshQi9Hd8mNZbkoROxoS56eIzehFSlX4YwHnF47AR1+fPOe7Q33Cgzd6d9xqksiMH7sWK2mADIlB66vZdWuk3Me0UMB22Biy1RQbSRMivu79MxCofsympoL/5CFjJLd1u37kxjuRWVLjJS84Rr3L2W7R7Exnno/giC+L/Dv711mjgstmtlAQm5ZINvFvoLA1eFTDs6nlCs3dpJSiq3fsBUMT9FtudzS5As54jeT/8MB66fJJ0A1LQ/v5CW8ACQYseFSIoOKErD3xU7QLIJERUn++6CVMPvZo67jVbTY+GCXYfW4gGVZQIDAQAB\n-----END RSA PUBLIC KEY-----";
        let keys = SigningKeySet::new(pem, Some(&unknown.to_string())).unwrap();
        assert!(keys.key_ids().is_empty());
    }

    #[test]
    fn key_ids_are_listed_once_in_the_sets_order() {
        let rsa = vector_key("lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ");
        let hybrid = vector_key("bJ8aA7ZIsHYNGb4GVaIxupyHLmFNuU1jThxqAXK0Sio");
        let mut unnamed = rsa.clone();
        unnamed.as_object_mut().unwrap().remove("kid");
        let keys = key_set(json!({"keys": [hybrid, unnamed, rsa, hybrid]})).unwrap();
        assert_eq!(
            keys.key_ids(),
            ["bJ8aA7ZIsHYNGb4GVaIxupyHLmFNuU1jThxqAXK0Sio", "lkFXHeUW1q0X6SOjysvVEqiYMoqxY81lv_tOMACbnfQ"]
        );
    }

    #[test]
    fn tokens_that_are_not_compact_jws_are_refused() {
        let keys = vector_key_set();
        let token = vector_token("RS256, naming its key");
        assert!(keys.verifies(&token));
        for broken in [
            format!("{token}."),
            format!(".{token}"),
            token.replacen('.', "..", 1),
            token.replacen('.', ". ", 1),
            format!(" {token}"),
            token.replace('.', "=."),
            String::new(),
        ] {
            assert!(!keys.verifies(&broken), "{broken:?}");
        }
        let (rest, _) = token.rsplit_once('.').unwrap();
        assert!(!keys.verifies(&format!("{rest}.")), "no signature");
    }
}
