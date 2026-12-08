//! Activation against a real Moonbase store: request, poll, fulfil as a trial,
//! poll again, and re-validate online, once with the key set and once with the
//! public key alone.
//!
//! Off by default. Run with `MOONBASE_LIVE_TESTS=1`; it uses the public demo store
//! unless `MOONBASE_ENDPOINT`, `MOONBASE_PRODUCT_ID`, `MOONBASE_KEY_SET` (or
//! `MOONBASE_PUBLIC_KEY`, or both) and `MOONBASE_ACCOUNT_ID` say otherwise.

#![cfg(feature = "ureq-transport")]

use std::collections::BTreeMap;
use std::env;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use moonbase::{
    ActivationMethod, HttpRequest, HttpTransport, License, Licensing, LicensingOptions, Method, Platform,
    StaticDeviceIdResolver, UreqTransport,
};

/// The demo store's license keys, as `/api/key/jwks/licenses` serves them: its RSA
/// key and its ML-DSA-65-ES384 key.
const DEMO_KEY_SET: &str = concat!(
    r#"{"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"JGt2M01K8JHFG0jFnNo6Wwn2w7MkqWXYj9p1tHayH"#,
    r#"oI","n":"utOqeUiPMgYjAwQ53CyKhJSqojr2bejce0CshQi9Hd8mNZbkoROxoS56eIzehFSlX4YwHnF47AR1-fPOe7Q33Cg"#,
    r#"zd6d9xqksiMH7sWK2mADIlB66vZdWuk3Me0UMB22Biy1RQbSRMivu79MxCofsympoL_5CFjJLd1u37kxjuRWVLjJS84Rr3L2"#,
    r#"W7R7Exnno_giC-L_Dv711mjgstmtlAQm5ZINvFvoLA1eFTDs6nlCs3dpJSiq3fsBUMT9FtudzS5As54jeT_8MB66fJJ0A1LQ"#,
    r#"_v5CW8ACQYseFSIoOKErD3xU7QLIJERUn--6CVMPvZo67jVbTY-GCXYfW4gGVZQ","e":"AQAB"},{"kty":"AKP","use":"#,
    r#""sig","alg":"ML-DSA-65-ES384","kid":"mdDkzIVo6kpODJqoTE_9lwZpROABTdAwQMgwwq21Zlw","pub":"yD2ca87"#,
    r#"uOiGso7QKf4BKu1M5Egk32OBOQpuhZnyuX0uav1-dod928XGPAF1VmJnXe-Dg9hGo5CtcIG7ZgZlNn_3_3vPc8MOxcDtobQM"#,
    r#"f8WCql--b799LWytn-E-rtvkwHtzgToWvHDMnX2mJqC1KIcir5w0vmkvjfMLvSF84vJrtwJc1sXttI9ISsvWcmxKEQKdrEUx"#,
    r#"9WRHiMgAHzHaL9_1fRL1qIprkOPEsgSM-JV3LHKxmI9G1aL0bClHz5TvA1jCrxrqG8XwZR3QrYQa-9clq8HF8Nh9Tp2Y31fm"#,
    r#"JLXb4CMzGI-WWALgTwm-wQukCAEkcrytApQhKVnfVo837ze5UJBtsgJzoXtBofB5tBF-N591OJjEfP-sNyaLojeFrspBGCwQ"#,
    r#"rbDuBPeZpzstekDU-KW8hhEcLjgsMMD2qyZWYGgpUS4fVFUw2xL0Twp07jx5piWJhe2PugQ-D6lMaari58NJ-LMKD13uqcDc"#,
    r#"rkqH3iEMpHzH_tdv4SW7cXFvspMUY-EGZ7jINrtgQ9Fk4wiK9IIjfWnn8TCedSafam3FMzyEBKt3FJ4LflcS4L0bYTJlm1Fo"#,
    r#"zltBKOFZlOvgjJ9HLOUScVYBRNzYyao_d-nBQE1nXf2bBflplTfjB-YqZDXjmMEqjKGHZkJoTbPW90NQLZWSkEMe9U3BiHgq"#,
    r#"uWUwqKP-e588qg1nt49qm9RKs5VQ76Cenz5qVz4z2xKWNHBe330Cml_KQMn8nsoXmIYZ-abrffPZFfUZ6QNDzfijYZ2bC6JU"#,
    r#"r8Xj9_rHJW6d0fJULOsqG4M4js0m7Whk3WT11sPtZR9PZiSPtU-7SMZ8JqiobUUSC1KaOEjDOg1jo6P9X7yU4NCx6HAtP0Zd"#,
    r#"TmyWnsPfq88YLXAMFKl9AXWWF13fd70TziLi6MWAGeLvviy9jUXrW1TDIc9tcJkVqO5UNzqNoscJazO4vQAzLxBMiKyM5UKG"#,
    r#"t137y5sjtVWyfL4RztZb9zCPHzuxdn4tWRre24Jk3czSQFCK7Mhx9zyFRLd2dig-s0zEPV6dWNKz1rX7omf9gdC6viKv-Oqj"#,
    r#"BiKLdQxeAryeHBc8Uh6Z6_h8nASOlyQzo6FEFgQRSqECoBL_DkYH0AwYV-5D_-UmmmsJdfSI2e_f7AF8ckxxn6T3o3Mfq-cK"#,
    r#"FQh9yRbmt2LTPZ4S5cXZ1lg1gFxa7MR1kNvA01PKzA53ulEJpxB2y2QR2yanuVlBYpAm-41-FkxLGBWJsBt7f4LC87ImHM59"#,
    r#"xcHjF0-o6Q2BsIluVnUk-mS_cD2fniTuPd_7dn0qbEYKntbtTjdn4Q6prbRl3feqqWY_pkn68Ob_2QfmMaXvr67ARP6JvUK2"#,
    r#"I2-UJ5EcOj7rpriWwDoSE2Y4IB5jaSXXaLKMQhlKV3n503Rb2nF6fa8lpsTVGAqDrsxej5f4vBVgYwlnhbFl0jjlhejyzoa2"#,
    r#"onnOvt_buioNZ3EFrfPgGUFkkIz3ap8clBQm-nkY9xx8QK5SF9P_zvEHaolQeLNPie_x76-Hvq-__OR9R1ZDlAHjtWj67HX1"#,
    r#"ZNLmZtfL22pguiTRx9cpBHvyAQo_tsgOhby6bIQmg3IO2sBnKRYW1GrPhFLV6vwd2Awt7q529u3oR28OzM-95UXabgqQiE6g"#,
    r#"lIMbvSIvvhhTMP5mo8pQmKfjkELj5y08UKqc8slk28gKiyeQScKMQniBz2jz1k64r6b_gE3A8tJAILfT9hJdLab_V1Hn0nrp"#,
    r#"hObZPZHJSk-JtmMGu0uxRXp22YJ7rL9zng5cHDQ5fbrG8qNwmD_uwtwHf1PKlg-kLv8SL2URv8_2C_t6wl52jXnd7RhIzHNt"#,
    r#"bhxoI51_IyE9kFSPJEiE4_YRaveA8noYaqdNCHUlxog03bYLY7bDmJ2_EqiHvgxQ_nRKhFcNLn7Qq_j6-f13nrEH-iNfffsb"#,
    r#"UnbHXibOiIUtYdDCP0qhEzuEaAhZZd1oG5ihYhXkuDyCfS-SQvRd5HbtvNdwlMnFwZD5HAmTnjoALIT0xJabf3EU1rM41WOK"#,
    r#"hjheegLw5yc93Pt4WPn7xa5igsQZEwZ4eTo_WFT4UHpfTvU5kpbWim2K43k_6iG9NF3YQucBqpT8l4zU77uLFkgkmsNpffR1"#,
    r#"9Pdx-nz407LfGVQCpzfkq_tZOPTgzW2smWIs4fdavHjM3FaSjIIc1bU8-NriTH1ccVCV-jVsatuGvmLxqi542exxt-ekkiYr"#,
    r#"rhUaM_QeTV7GiDsdyMfxSNP9hrPwVrPjFxKnPo0epXyVENXM0etifQtki7y5AG1pUPRPvV9UyaAm_ly9o-yLJgv0sdCnybo2"#,
    r#"Yl5yQEXYvwMNtYQwFSLylbosYBAanK4wuy-CIly8nefpliVCeF_ZcHTxGne4bRJ5CWWTTSAkz19PLLkplth_q55y3_abYY42"#,
    r#"V_WnfppkSy_PCBMncw_SXDK85e_1t0TXYm-lWMHxSs_96e4J2av8bt46SKcdM0Ko3gU5fsPVLPrfAeixxqc6OUHsloQJKp-2"#,
    r#"lxE7gprSMGGlEaA4hqLttVU-B3SlO99OV9pmybrgW52jbgF9wQZx5PJWSQoVsVxe_svpexjpSemhZUNLAmNeFoDj-ceUeHL8"#,
    r#"GzLYEi9_hpUlTh7fnKkAHFvIbQDI3usIlq_Ex8uJ__F2wXxl5n_ZHUcNZM0nthluaAmmBMcUG9jLMkFfeNI17SteRmBvDRtp"#,
    r#"lWuC5RSkfzq2o8MW6PiHo-qnVW1VpYHuumhVt"}]}"#,
);

/// The demo store's RSA key, as PEM.
const DEMO_PUBLIC_KEY: &str = "-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEAutOqeUiPMgYjAwQ53CyKhJSqojr2bejce0CshQi9Hd8mNZbkoROx
oS56eIzehFSlX4YwHnF47AR1+fPOe7Q33Cgzd6d9xqksiMH7sWK2mADIlB66vZdW
uk3Me0UMB22Biy1RQbSRMivu79MxCofsympoL/5CFjJLd1u37kxjuRWVLjJS84Rr
3L2W7R7Exnno/giC+L/Dv711mjgstmtlAQm5ZINvFvoLA1eFTDs6nlCs3dpJSiq3
fsBUMT9FtudzS5As54jeT/8MB66fJJ0A1LQ/v5CW8ACQYseFSIoOKErD3xU7QLIJ
ERUn++6CVMPvZo67jVbTY+GCXYfW4gGVZQIDAQAB
-----END RSA PUBLIC KEY-----";

fn live() -> bool {
    matches!(env::var("MOONBASE_LIVE_TESTS").as_deref(), Ok("1" | "true" | "TRUE"))
}

fn env_var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

fn env_or(name: &str, fallback: &str) -> String {
    env_var(name).unwrap_or_else(|| fallback.to_owned())
}

fn options(public_key: String, key_set: Option<String>) -> LicensingOptions {
    let mut options = LicensingOptions::new(
        env_or("MOONBASE_ENDPOINT", "https://demo.moonbase.sh"),
        env_or("MOONBASE_PRODUCT_ID", "demo-app"),
        public_key,
    )
    .platform(Platform::Unknown)
    .application_version("0.1.0-test")
    .metadata("suite", "moonbase-rs")
    // Every validate_token_online call goes to the API instead of throttling.
    .online_validation_min_interval(Duration::ZERO);
    options.key_set = key_set;
    if let Some(account) = env_var("MOONBASE_ACCOUNT_ID") {
        options.account_id = Some(account);
    }
    options
}

/// The `alg` in a token's header.
fn algorithm(token: &str) -> String {
    let header = token.split('.').next().unwrap();
    let header: serde_json::Value =
        serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(header).unwrap()).unwrap();
    header["alg"].as_str().unwrap().to_owned()
}

/// Activates a new device with a trial through the browser flow, as a customer
/// clicking "Start trial" would, and re-validates the license online. Returns the
/// license as activated and as re-validated, both checked against the configured
/// keys on the way in.
fn activate_trial(options: &LicensingOptions) -> (License, License) {
    let unique = format!("moonbase-rs-test-{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    let transport = Arc::new(UreqTransport::new());
    let licensing = Licensing::builder(options.clone())
        .device_id_resolver(Arc::new(StaticDeviceIdResolver::new("Moonbase Rust Test", unique)))
        .transport(transport.clone())
        .build()
        .unwrap();

    let activation = licensing.request_activation(ActivationMethod::Online).unwrap();
    assert!(!activation.id.is_empty());
    assert!(!activation.request_url.is_empty());
    assert!(!activation.browser_url.is_empty());
    assert!(licensing.get_requested_activation(&activation).unwrap().is_none());

    let fulfil = HttpRequest {
        method: Method::Post,
        url: format!("{}/api/customer/activations/{}/trial", options.endpoint.trim_end_matches('/'), activation.id),
        headers: BTreeMap::from([
            ("Accept".to_owned(), "application/json".to_owned()),
            ("User-Agent".to_owned(), "moonbase-rs-live-test".to_owned()),
            ("x-mb-client".to_owned(), "moonbase-rs".to_owned()),
        ]),
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(30),
        body: String::new(),
    };
    let response = transport.send(&fulfil).unwrap();
    assert!((200..300).contains(&response.status), "{}: {}", response.status, response.body);

    let mut fulfilled = None;
    for _ in 0..20 {
        thread::sleep(Duration::from_secs(1));
        if let Some(license) = licensing.get_requested_activation(&activation).unwrap() {
            fulfilled = Some(license);
            break;
        }
    }
    let license = fulfilled.expect("the trial activation was fulfilled");
    assert!(license.trial);
    assert_eq!(license.licensed_product.id, options.product_id);

    let revalidated = licensing.validate_token_online(&license.token).unwrap();
    assert_eq!(revalidated.id, license.id);
    assert_eq!(revalidated.activation_id, license.activation_id);
    assert!(revalidated.validated_at >= license.validated_at);
    (license, revalidated)
}

#[test]
fn live_activation_flow() {
    if !live() {
        return;
    }
    // The demo store's key set, unless a store of your own is given a key of its own.
    let (public_key, key_set) = match (env_var("MOONBASE_PUBLIC_KEY"), env_var("MOONBASE_KEY_SET")) {
        (None, None) => (String::new(), Some(DEMO_KEY_SET.to_owned())),
        (public_key, key_set) => (public_key.unwrap_or_default(), key_set),
    };
    let on_the_demo_store = env_var("MOONBASE_ENDPOINT").is_none() && key_set.as_deref() == Some(DEMO_KEY_SET);
    let (license, revalidated) = activate_trial(&options(public_key, key_set));

    // The demo store signs with its post-quantum key for an app that holds it.
    if on_the_demo_store {
        assert_eq!(algorithm(&license.token), "ML-DSA-65-ES384");
        assert_eq!(algorithm(&revalidated.token), "ML-DSA-65-ES384");
    }
}

#[test]
fn live_activation_with_the_public_key_alone() {
    if !live() {
        return;
    }
    let public_key = match (env_var("MOONBASE_ENDPOINT"), env_var("MOONBASE_PUBLIC_KEY")) {
        (_, Some(public_key)) => public_key,
        (None, None) => DEMO_PUBLIC_KEY.to_owned(),
        // A store of your own needs its own public key for this one.
        (Some(_), None) => return,
    };
    let (license, revalidated) = activate_trial(&options(public_key, None));

    // An app without a key set names no keys, so Moonbase signs with RSA.
    assert_eq!(algorithm(&license.token), "RS256");
    assert_eq!(algorithm(&revalidated.token), "RS256");
}
