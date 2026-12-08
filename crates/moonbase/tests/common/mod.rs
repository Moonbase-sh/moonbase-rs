#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use ml_dsa::{ExpandedSigningKey, MlDsa44, MlDsa65};
use moonbase::{
    HttpRequest, HttpResponse, HttpTransport, LicenseStore, Licensing, LicensingOptions, MemoryLicenseStore, Platform,
    StaticDeviceIdResolver,
};
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P384_SHA384_ASN1_SIGNING, EcdsaKeyPair, EcdsaSigningAlgorithm, KeyPair as _,
    RSA_PKCS1_SHA256, RsaKeyPair, RsaPublicKeyComponents,
};
use serde_json::{Value, json};

pub const PUBLIC_KEY: &str = include_str!("../fixtures/signing-public.pem");
pub const PUBLIC_KEY_PKCS1: &str = include_str!("../fixtures/signing-public-pkcs1.pem");
pub const OTHER_PUBLIC_KEY: &str = include_str!("../fixtures/other-public.pem");
const SIGNING_KEY: &[u8] = include_bytes!("../fixtures/signing-private.pk8");
const OTHER_KEY: &[u8] = include_bytes!("../fixtures/other-private.pk8");

pub const DEVICE_ID: &str = "device-id";

/// What `/revoke` answers for an activation of a product whose seller doesn't let
/// customers revoke them.
pub const NOT_REVOCABLE: &str = r#"{"title":"Not allowed","status":403,"detail":"Activations of this product can only be revoked by the seller","errorType":"LicenseNotRevocable"}"#;

/// Which key signs a test token.
#[derive(Clone, Copy)]
pub enum Signer {
    Moonbase,
    SomeoneElse,
}

pub fn now_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn rsa_key(signer: Signer) -> RsaKeyPair {
    RsaKeyPair::from_pkcs8(match signer {
        Signer::Moonbase => SIGNING_KEY,
        Signer::SomeoneElse => OTHER_KEY,
    })
    .expect("fixture keys are valid PKCS#8")
}

/// The signer's RSA key as a JWK, as `/api/key/jwks/licenses` lists one.
pub fn rsa_jwk(kid: &str, signer: Signer) -> Value {
    let key = RsaPublicKeyComponents::<Vec<u8>>::from(rsa_key(signer).public());
    json!({"kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid, "n": b64url(&key.n), "e": b64url(&key.e)})
}

/// A JWK Set of these keys, as JSON.
pub fn key_set(keys: &[Value]) -> String {
    json!({ "keys": keys }).to_string()
}

pub fn make_token_with(signer: Signer, payload: &Value, header: &Value) -> String {
    let key = rsa_key(signer);
    let signing_input = format!("{}.{}", b64url(header.to_string().as_bytes()), b64url(payload.to_string().as_bytes()));
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signing_input.as_bytes(), &mut signature).expect("signing works");
    format!("{signing_input}.{}", b64url(&signature))
}

pub fn make_token(payload: &Value) -> String {
    make_token_with(Signer::Moonbase, payload, &json!({"alg": "RS256", "typ": "JWT"}))
}

/// An RS256 token by Moonbase's fixture key whose header names a key.
pub fn make_token_naming(kid: &str, payload: &Value) -> String {
    make_token_with(Signer::Moonbase, payload, &json!({"alg": "RS256", "kid": kid, "typ": "JWT"}))
}

pub const ML_DSA_44_ES256: &str = "ML-DSA-44-ES256";
pub const ML_DSA_65_ES384: &str = "ML-DSA-65-ES384";
const PREFIX: &[u8] = b"CompositeAlgorithmSignatures2025";

/// The post-quantum composites Moonbase signs with, with the parameters RFC 10073
/// and draft-ietf-jose-pq-composite-sigs give them, written out here apart from the
/// SDK's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hybrid {
    MlDsa44Es256,
    MlDsa65Es384,
}

impl Hybrid {
    pub fn alg(self) -> &'static str {
        match self {
            Self::MlDsa44Es256 => ML_DSA_44_ES256,
            Self::MlDsa65Es384 => ML_DSA_65_ES384,
        }
    }

    fn label(self) -> &'static [u8] {
        match self {
            Self::MlDsa44Es256 => b"COMPSIG-MLDSA44-ECDSA-P256-SHA256",
            Self::MlDsa65Es384 => b"COMPSIG-MLDSA65-ECDSA-P384-SHA512",
        }
    }

    fn pre_hash(self) -> &'static ring::digest::Algorithm {
        match self {
            Self::MlDsa44Es256 => &ring::digest::SHA256,
            Self::MlDsa65Es384 => &ring::digest::SHA512,
        }
    }

    fn ecdsa(self) -> &'static EcdsaSigningAlgorithm {
        match self {
            Self::MlDsa44Es256 => &ECDSA_P256_SHA256_ASN1_SIGNING,
            Self::MlDsa65Es384 => &ECDSA_P384_SHA384_ASN1_SIGNING,
        }
    }

    pub fn ml_dsa_signature_length(self) -> usize {
        match self {
            Self::MlDsa44Es256 => 2420,
            Self::MlDsa65Es384 => 3309,
        }
    }

    /// The key this composite's test tokens are signed with.
    pub fn key(self) -> &'static HybridKey {
        static ML_DSA_44: OnceLock<HybridKey> = OnceLock::new();
        static ML_DSA_65: OnceLock<HybridKey> = OnceLock::new();
        match self {
            Self::MlDsa44Es256 => ML_DSA_44.get_or_init(|| HybridKey::new(self, 7)),
            Self::MlDsa65Es384 => ML_DSA_65.get_or_init(|| HybridKey::new(self, 9)),
        }
    }

    /// A key of this composite that is not Moonbase's.
    pub fn other_key(self) -> &'static HybridKey {
        static ML_DSA_44: OnceLock<HybridKey> = OnceLock::new();
        static ML_DSA_65: OnceLock<HybridKey> = OnceLock::new();
        match self {
            Self::MlDsa44Es256 => ML_DSA_44.get_or_init(|| HybridKey::new(self, 8)),
            Self::MlDsa65Es384 => ML_DSA_65.get_or_init(|| HybridKey::new(self, 10)),
        }
    }
}

enum MlDsaSigningKey {
    MlDsa44(Box<ExpandedSigningKey<MlDsa44>>),
    MlDsa65(Box<ExpandedSigningKey<MlDsa65>>),
}

/// A composite key pair: ML-DSA from a fixed seed, ECDSA made fresh.
pub struct HybridKey {
    hybrid: Hybrid,
    ml_dsa: MlDsaSigningKey,
    ecdsa: EcdsaKeyPair,
}

impl HybridKey {
    fn new(hybrid: Hybrid, seed: u8) -> Self {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(hybrid.ecdsa(), &random).unwrap();
        let seed = ml_dsa::B32::from([seed; 32]);
        let ml_dsa = match hybrid {
            Hybrid::MlDsa44Es256 => MlDsaSigningKey::MlDsa44(Box::new(ExpandedSigningKey::from_seed(&seed))),
            Hybrid::MlDsa65Es384 => MlDsaSigningKey::MlDsa65(Box::new(ExpandedSigningKey::from_seed(&seed))),
        };
        Self { hybrid, ml_dsa, ecdsa: EcdsaKeyPair::from_pkcs8(hybrid.ecdsa(), pkcs8.as_ref(), &random).unwrap() }
    }

    /// The key as a JWK, as `/api/key/jwks/licenses` lists one: the ML-DSA public key
    /// followed by the uncompressed ECDSA point.
    pub fn jwk(&self, kid: &str) -> Value {
        let ml_dsa = match &self.ml_dsa {
            MlDsaSigningKey::MlDsa44(key) => key.verifying_key().encode().to_vec(),
            MlDsaSigningKey::MlDsa65(key) => key.verifying_key().encode().to_vec(),
        };
        let public_key = [ml_dsa.as_slice(), self.ecdsa.public_key().as_ref()].concat();
        json!({"kty": "AKP", "use": "sig", "alg": self.hybrid.alg(), "kid": kid, "pub": b64url(&public_key)})
    }

    fn sign_ml_dsa(&self, message: &[u8]) -> Vec<u8> {
        let label = self.hybrid.label();
        match &self.ml_dsa {
            MlDsaSigningKey::MlDsa44(key) => key.sign_deterministic(message, label).unwrap().encode().to_vec(),
            MlDsaSigningKey::MlDsa65(key) => key.sign_deterministic(message, label).unwrap().encode().to_vec(),
        }
    }

    fn sign_ecdsa(&self, message: &[u8]) -> Vec<u8> {
        self.ecdsa.sign(&SystemRandom::new(), message).unwrap().as_ref().to_vec()
    }
}

/// How a hybrid test token's signature is spoiled, if it is.
#[derive(Clone, Copy, Debug)]
pub enum Breakage {
    None,
    MlDsaBitFlipped,
    EcdsaBitFlipped,
    MlDsaByAnotherKey,
    EcdsaByAnotherKey,
}

/// A token signed with `hybrid` by [`Hybrid::key`], spoiled as `breakage` says.
pub fn make_hybrid_token(hybrid: Hybrid, payload: &Value, header: &Value, breakage: Breakage) -> String {
    let signing_input = format!("{}.{}", b64url(header.to_string().as_bytes()), b64url(payload.to_string().as_bytes()));
    let digest = ring::digest::digest(hybrid.pre_hash(), signing_input.as_bytes());
    let message = [PREFIX, hybrid.label(), &[0], digest.as_ref()].concat();

    let (key, other) = (hybrid.key(), hybrid.other_key());
    let mut ml_dsa = match breakage {
        Breakage::MlDsaByAnotherKey => other.sign_ml_dsa(&message),
        _ => key.sign_ml_dsa(&message),
    };
    let mut ecdsa = match breakage {
        Breakage::EcdsaByAnotherKey => other.sign_ecdsa(&message),
        _ => key.sign_ecdsa(&message),
    };
    assert_eq!(ml_dsa.len(), hybrid.ml_dsa_signature_length());
    match breakage {
        Breakage::MlDsaBitFlipped => ml_dsa[100] ^= 0x01,
        // The last byte is inside s, so the DER stays well formed.
        Breakage::EcdsaBitFlipped => *ecdsa.last_mut().unwrap() ^= 0x01,
        _ => {}
    }
    format!("{signing_input}.{}", b64url(&[ml_dsa, ecdsa].concat()))
}

/// A token signed with `hybrid` by [`Hybrid::key`] whose header names `kid`.
pub fn make_hybrid_token_naming(hybrid: Hybrid, kid: &str, payload: &Value) -> String {
    make_hybrid_token(hybrid, payload, &json!({"alg": hybrid.alg(), "kid": kid, "typ": "JWT"}), Breakage::None)
}

/// The claims a Moonbase license token carries, valid for an hour and validated
/// half a minute ago.
pub fn claims_for(device_id: &str) -> Value {
    let now = now_seconds();
    json!({
        "iss": "tenant-1",
        "aud": "demo-app",
        "iat": now - 60,
        "nbf": now - 60,
        "exp": now + 3600,
        "id": "activation-123",
        "l:id": "license-123",
        "trial": false,
        "method": "Online",
        "sig": device_id,
        "validated": now - 30,
        "p:id": "demo-app",
        "p:name": "Demo Product",
        "p:rel": "1.2.3",
        "sp:owned": "demo-app-pro,demo-app-extra",
        "s:id": "subscription-123",
        "u:id": "user-123",
        "u:name": "Jane Developer",
        "u:email": "jane@example.com",
        "p:properties": {"tier": "pro"},
        "u:properties": {"company": "Acme"},
        "l:properties": {"seats": 3},
    })
}

pub fn claims() -> Value {
    claims_for(DEVICE_ID)
}

pub fn with(mut claims: Value, key: &str, value: Value) -> Value {
    claims[key] = value;
    claims
}

pub fn without(mut claims: Value, key: &str) -> Value {
    claims.as_object_mut().unwrap().remove(key);
    claims
}

/// Records every request and answers from a queue. An empty queue fails the
/// request the way an unreachable server would.
#[derive(Default)]
pub struct RecordingTransport {
    pub requests: Mutex<Vec<HttpRequest>>,
    pub responses: Mutex<VecDeque<HttpResponse>>,
}

impl RecordingTransport {
    pub fn new(responses: impl IntoIterator<Item = HttpResponse>) -> Arc<Self> {
        Arc::new(Self { requests: Mutex::default(), responses: Mutex::new(responses.into_iter().collect()) })
    }

    pub fn push(&self, response: HttpResponse) {
        self.responses.lock().unwrap().push_back(response);
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl HttpTransport for RecordingTransport {
    fn send(&self, request: &HttpRequest) -> moonbase::Result<HttpResponse> {
        self.requests.lock().unwrap().push(request.clone());
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| moonbase::ApiError::unreachable("No mock HTTP response queued").into())
    }
}

pub fn options() -> LicensingOptions {
    let mut options = LicensingOptions::new("https://demo.moonbase.sh/", "demo-app", PUBLIC_KEY)
        .account_id("tenant-1")
        .platform(Platform::Mac)
        .application_version("1.2.3")
        .client_info("tauri-plugin-moonbase/9.9 (Tauri 2; TestOS)")
        .metadata("channel", "test")
        .http_timeouts(Duration::from_millis(1234), Duration::from_millis(5678));
    options.online_validation_min_interval = Duration::from_secs(5 * 60);
    options
}

pub struct Fixture {
    pub licensing: Licensing,
    pub transport: Arc<RecordingTransport>,
    pub store: Arc<dyn LicenseStore>,
}

pub fn fixture_with(
    options: LicensingOptions,
    responses: impl IntoIterator<Item = HttpResponse>,
    store: Arc<dyn LicenseStore>,
    device_name: &str,
    device_id: &str,
) -> Fixture {
    let transport = RecordingTransport::new(responses);
    let licensing = Licensing::builder(options)
        .store(store.clone())
        .device_id_resolver(Arc::new(StaticDeviceIdResolver::new(device_name, device_id)))
        .transport(transport.clone())
        .build()
        .expect("the fixture configuration is valid");
    Fixture { licensing, transport, store }
}

pub fn fixture(responses: impl IntoIterator<Item = HttpResponse>) -> Fixture {
    fixture_with(options(), responses, Arc::new(MemoryLicenseStore::new()), "Test Device", DEVICE_ID)
}

pub fn ok(body: impl Into<String>) -> HttpResponse {
    HttpResponse::new(200, body)
}

pub fn activation_response() -> HttpResponse {
    ok(
        r#"{"id":"request-123","request":"https://demo.moonbase.sh/api/client/activations/request-123?format=JWT","browser":"https://demo.moonbase.sh/activate?token=request-123"}"#,
    )
}

pub fn poll_request() -> moonbase::ActivationRequest {
    moonbase::ActivationRequest {
        id: "request-123".into(),
        request_url: "https://demo.moonbase.sh/api/client/activations/request-123?format=JWT".into(),
        browser_url: String::new(),
        method: moonbase::ActivationMethod::Online,
    }
}

/// A `YYYY-MM-DDTHH:MM:SSZ` time, for comparing what the SDK read.
pub fn iso(text: &str) -> SystemTime {
    let number = |range: std::ops::Range<usize>| text[range].parse::<i64>().expect("a well-formed test time");
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    // Howard Hinnant's days_from_civil.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + number(11..13) * 3_600 + number(14..16) * 60 + number(17..19);
    if seconds >= 0 {
        UNIX_EPOCH + Duration::from_secs(seconds as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(seconds.unsigned_abs())
    }
}

pub fn epoch_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs() as i64,
        Err(before) => -(before.duration().as_secs() as i64),
    }
}
