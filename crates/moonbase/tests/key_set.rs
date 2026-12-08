//! Key sets: which key checks a token, ML-DSA-44-ES256 and ML-DSA-65-ES384 licenses,
//! and how a key set is configured. `signature-vectors.json` is run against the key set itself, in
//! `src/signing.rs`; these go through the public validator and facade.

mod common;

use std::sync::Arc;

use common::*;
use moonbase::{Error, LicenseValidator, Licensing, LicensingOptions, MemoryLicenseStore, StaticDeviceIdResolver};
use serde_json::json;

const MOONBASE_KID: &str = "moonbase-rsa";
const OTHER_KID: &str = "someone-else-rsa";
const HYBRID_KID: &str = "moonbase-ml-dsa-44-es256";
const ML_DSA_65_KID: &str = "moonbase-ml-dsa-65-es384";
const HYBRIDS: [Hybrid; 2] = [Hybrid::MlDsa44Es256, Hybrid::MlDsa65Es384];

/// The kid [`account_keys`] lists the composite's key under.
fn kid_of(hybrid: Hybrid) -> &'static str {
    match hybrid {
        Hybrid::MlDsa44Es256 => HYBRID_KID,
        Hybrid::MlDsa65Es384 => ML_DSA_65_KID,
    }
}

fn validator_with(options: LicensingOptions) -> moonbase::Result<LicenseValidator> {
    LicenseValidator::new(
        &options.account_id("tenant-1"),
        Arc::new(StaticDeviceIdResolver::new("Test Device", DEVICE_ID)),
    )
}

fn key_set_validator(keys: &[serde_json::Value]) -> LicenseValidator {
    validator_with(LicensingOptions::with_key_set("https://demo.moonbase.sh", "demo-app", key_set(keys))).unwrap()
}

/// Moonbase's RSA key and its hybrid keys, as an account's key set lists them.
fn account_keys() -> Vec<serde_json::Value> {
    let mut keys = vec![rsa_jwk(MOONBASE_KID, Signer::Moonbase)];
    keys.extend(HYBRIDS.map(|hybrid| hybrid.key().jwk(kid_of(hybrid))));
    keys
}

fn pem_validator() -> LicenseValidator {
    validator_with(LicensingOptions::new("https://demo.moonbase.sh", "demo-app", PUBLIC_KEY)).unwrap()
}

fn is_invalid(result: moonbase::Result<moonbase::License>) -> bool {
    matches!(result, Err(Error::LicenseInvalid(_)))
}

#[test]
fn a_hybrid_license_validates_against_the_key_set() {
    for hybrid in HYBRIDS {
        let token = make_hybrid_token_naming(hybrid, kid_of(hybrid), &claims());
        let license = key_set_validator(&account_keys()).validate_token(&token).unwrap();
        assert_eq!(license.id, "license-123", "{hybrid:?}");
        assert_eq!(license.token, token);

        // With no kid, every key for the token's alg is tried.
        let unnamed = make_hybrid_token(hybrid, &claims(), &json!({"alg": hybrid.alg()}), Breakage::None);
        assert!(key_set_validator(&account_keys()).validate_token(&unnamed).is_ok(), "{hybrid:?}");
    }
}

#[test]
fn a_hybrid_license_with_either_half_broken_is_invalid() {
    let validator = key_set_validator(&account_keys());
    for hybrid in HYBRIDS {
        let header = json!({"alg": hybrid.alg(), "kid": kid_of(hybrid)});
        for breakage in [
            Breakage::MlDsaBitFlipped,
            Breakage::EcdsaBitFlipped,
            Breakage::MlDsaByAnotherKey,
            Breakage::EcdsaByAnotherKey,
        ] {
            let token = make_hybrid_token(hybrid, &claims(), &header, breakage);
            assert!(is_invalid(validator.validate_token(&token)), "{hybrid:?}, {breakage:?}");
        }
        // Every claim is under the signature.
        let token = make_hybrid_token_naming(hybrid, kid_of(hybrid), &claims());
        let parts: Vec<&str> = token.split('.').collect();
        let tampered = format!(
            "{}.{}.{}",
            parts[0],
            b64url(with(claims(), "trial", json!(true)).to_string().as_bytes()),
            parts[2]
        );
        assert!(is_invalid(validator.validate_token(&tampered)), "{hybrid:?}");
    }
}

#[test]
fn a_hybrid_license_signed_by_another_key_is_invalid() {
    for hybrid in HYBRIDS {
        let theirs =
            key_set_validator(&[rsa_jwk(MOONBASE_KID, Signer::Moonbase), hybrid.other_key().jwk(kid_of(hybrid))]);
        let token = make_hybrid_token_naming(hybrid, kid_of(hybrid), &claims());
        assert!(is_invalid(theirs.validate_token(&token)), "{hybrid:?}");
    }
}

#[test]
fn the_kid_picks_the_one_key_a_token_is_checked_against() {
    let validator =
        key_set_validator(&[rsa_jwk(MOONBASE_KID, Signer::Moonbase), rsa_jwk(OTHER_KID, Signer::SomeoneElse)]);
    let named = |signer: Signer, kid: &str| {
        validator.validate_token(&make_token_with(signer, &claims(), &json!({"alg": "RS256", "kid": kid})))
    };

    assert!(named(Signer::Moonbase, MOONBASE_KID).is_ok());
    assert!(named(Signer::SomeoneElse, OTHER_KID).is_ok());
    // Named, a key is tried alone, even when another key in the set would verify.
    assert!(is_invalid(named(Signer::Moonbase, OTHER_KID)));
    assert!(is_invalid(named(Signer::SomeoneElse, MOONBASE_KID)));
    // A kid that isn't in the set, or none, falls back to every RS256 key.
    assert!(named(Signer::Moonbase, "a-key-this-app-has-never-seen").is_ok());
    assert!(validator.validate_token(&make_token(&claims())).is_ok());
}

#[test]
fn a_named_key_verifies_only_its_own_algorithm() {
    let validator = key_set_validator(&account_keys());
    for hybrid in HYBRIDS {
        // A hybrid token naming the RSA key.
        let token = make_hybrid_token_naming(hybrid, MOONBASE_KID, &claims());
        assert!(is_invalid(validator.validate_token(&token)), "{hybrid:?}");
    }
    // Each composite's token naming the other composite's key.
    let token = make_hybrid_token_naming(Hybrid::MlDsa44Es256, ML_DSA_65_KID, &claims());
    assert!(is_invalid(validator.validate_token(&token)));
    let token = make_hybrid_token_naming(Hybrid::MlDsa65Es384, HYBRID_KID, &claims());
    assert!(is_invalid(validator.validate_token(&token)));
    // An RS256 signature by the RSA key, under a hybrid header naming that key: the
    // header's alg only chooses among the keys, it never lends a key another alg.
    let confused = make_token_with(Signer::Moonbase, &claims(), &json!({"alg": ML_DSA_44_ES256, "kid": MOONBASE_KID}));
    assert!(is_invalid(validator.validate_token(&confused)));
    // An RS256 token naming a hybrid key.
    assert!(is_invalid(validator.validate_token(&make_token_naming(HYBRID_KID, &claims()))));
    assert!(is_invalid(validator.validate_token(&make_token_naming(ML_DSA_65_KID, &claims()))));
}

#[test]
fn a_token_naming_an_unknown_key_validates_against_the_pem_alone() {
    // What an app configured with the PEM sees once tokens carry a kid.
    let license = pem_validator().validate_token(&make_token_naming("a-key-this-app-has-never-seen", &claims()));
    assert_eq!(license.unwrap().id, "license-123");
    // The PEM key has no kid of its own, so naming any key falls back to it.
    assert!(pem_validator().validate_token(&make_token_naming(MOONBASE_KID, &claims())).is_ok());
}

#[test]
fn a_hybrid_license_is_invalid_with_the_pem_alone() {
    for hybrid in HYBRIDS {
        let token = make_hybrid_token_naming(hybrid, kid_of(hybrid), &claims());
        assert!(is_invalid(pem_validator().validate_token(&token)), "{hybrid:?}");
    }
}

#[test]
fn a_hybrid_key_has_to_be_the_size_of_its_composite() {
    // Each composite's public key under the other's alg is left out, which leaves
    // nothing to verify with.
    for (hybrid, alg) in [(Hybrid::MlDsa44Es256, ML_DSA_65_ES384), (Hybrid::MlDsa65Es384, ML_DSA_44_ES256)] {
        let mut jwk = hybrid.key().jwk("mislabeled");
        jwk["alg"] = json!(alg);
        let options = LicensingOptions::with_key_set("https://demo.moonbase.sh", "demo-app", key_set(&[jwk]));
        assert!(configuration_error(options).contains("no key this version of moonbase can verify with"), "{hybrid:?}");
    }
}

#[test]
fn the_pem_and_a_key_set_together_verify_what_either_would() {
    let options = LicensingOptions::new("https://demo.moonbase.sh", "demo-app", PUBLIC_KEY)
        .key_set(key_set(&[Hybrid::MlDsa44Es256.key().jwk(HYBRID_KID)]));
    let validator = validator_with(options).unwrap();
    assert!(validator.validate_token(&make_token(&claims())).is_ok());
    assert!(validator.validate_token(&make_token_naming("unknown", &claims())).is_ok());
    assert!(validator.validate_token(&make_hybrid_token_naming(Hybrid::MlDsa44Es256, HYBRID_KID, &claims())).is_ok());
    assert!(is_invalid(validator.validate_token(&make_token_with(
        Signer::SomeoneElse,
        &claims(),
        &json!({"alg": "RS256"})
    ))));
}

#[test]
fn a_signature_with_base64_padding_is_invalid() {
    // Compact JWS leaves padding out, and every Moonbase SDK refuses it.
    let token = make_token(&claims());
    let padded = format!("{token}==");
    assert!(pem_validator().validate_token(&token).is_ok());
    assert!(is_invalid(pem_validator().validate_token(&padded)));
}

#[test]
fn an_algorithm_this_version_does_not_verify_is_unsupported() {
    let token = make_token_with(Signer::Moonbase, &claims(), &json!({"alg": "ML-DSA-44", "kid": HYBRID_KID}));
    let error = key_set_validator(&account_keys()).validate_token(&token).unwrap_err();
    assert_eq!(error.to_string(), "License token algorithm is not supported");
}

fn build(options: LicensingOptions) -> moonbase::Result<Licensing> {
    Licensing::builder(options)
        .store(Arc::new(MemoryLicenseStore::new()))
        .device_id_resolver(Arc::new(StaticDeviceIdResolver::new("Test Device", DEVICE_ID)))
        .transport(RecordingTransport::new([]))
        .build()
}

fn configuration_error(options: LicensingOptions) -> String {
    match build(options) {
        Err(Error::Configuration(message)) => message,
        Err(other) => panic!("expected a configuration error, got {other:?}"),
        Ok(_) => panic!("expected a configuration error, got a working Licensing"),
    }
}

#[test]
fn a_key_set_or_a_public_key_has_to_be_given() {
    let endpoint = "https://demo.moonbase.sh";
    assert_eq!(
        configuration_error(LicensingOptions::new(endpoint, "demo-app", "")),
        "A public key or a key set must be given"
    );
    assert_eq!(
        configuration_error(LicensingOptions::new(endpoint, "demo-app", "  \n").key_set(" ")),
        "A public key or a key set must be given"
    );
    assert_eq!(
        configuration_error(LicensingOptions::with_key_set(endpoint, "demo-app", "{")),
        "The key set is not valid JSON"
    );
    assert!(
        configuration_error(LicensingOptions::with_key_set(endpoint, "demo-app", "[]")).contains("must be a JWK Set")
    );

    let unknown = key_set(&[json!({"kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "kid": "ed", "x": "AAAA"})]);
    assert!(
        configuration_error(LicensingOptions::with_key_set(endpoint, "demo-app", unknown.clone()))
            .contains("no key this version of moonbase can verify with")
    );
    // Beside the PEM, keys this version doesn't know are simply left out.
    assert!(build(LicensingOptions::new(endpoint, "demo-app", PUBLIC_KEY).key_set(unknown)).is_ok());
    // A PEM that doesn't parse is an error, key set or not.
    assert!(
        configuration_error(LicensingOptions::new(endpoint, "demo-app", "not a key").key_set(key_set(&account_keys())))
            .contains("not a supported RSA public key")
    );
}

#[test]
fn a_single_jwk_works_as_a_key_set() {
    let jwk = rsa_jwk(MOONBASE_KID, Signer::Moonbase).to_string();
    let validator =
        validator_with(LicensingOptions::with_key_set("https://demo.moonbase.sh", "demo-app", jwk)).unwrap();
    assert!(validator.validate_token(&make_token_naming(MOONBASE_KID, &claims())).is_ok());
}
