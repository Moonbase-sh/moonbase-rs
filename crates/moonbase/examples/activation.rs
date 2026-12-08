//! Activate through the browser from a terminal, and keep the license in
//! `license.mb` in the working directory.
//!
//! ```sh
//! MOONBASE_ENDPOINT=https://demo.moonbase.sh \
//! MOONBASE_PRODUCT_ID=demo-app \
//! MOONBASE_KEY_SET="$(cat moonbase-key-set.json)" \
//! cargo run -p moonbase --example activation
//! ```
//!
//! `MOONBASE_PUBLIC_KEY` takes your account's RSA public key as PEM, in place of the
//! key set or beside it. Without the variables it runs against Moonbase's public demo
//! store.

use std::env;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use moonbase::{ActivationMethod, FileLicenseStore, Licensing, LicensingOptions};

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

fn env_var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

fn env_or(name: &str, fallback: &str) -> String {
    env_var(name).unwrap_or_else(|| fallback.to_owned())
}

fn run() -> moonbase::Result<()> {
    // The demo store's key set, unless a store of your own is given a key of its own.
    let (public_key, key_set) = match (env_var("MOONBASE_PUBLIC_KEY"), env_var("MOONBASE_KEY_SET")) {
        (None, None) => (String::new(), Some(DEMO_KEY_SET.to_owned())),
        (public_key, key_set) => (public_key.unwrap_or_default(), key_set),
    };
    let mut options = LicensingOptions::new(
        env_or("MOONBASE_ENDPOINT", "https://demo.moonbase.sh"),
        env_or("MOONBASE_PRODUCT_ID", "demo-app"),
        public_key,
    );
    options.key_set = key_set;
    if let Ok(version) = env::var("MOONBASE_APP_VERSION") {
        options.application_version = Some(version);
    }
    if let Ok(account) = env::var("MOONBASE_ACCOUNT_ID") {
        options.account_id = Some(account);
    }

    let licensing = Licensing::builder(options).store(FileLicenseStore::new("license.mb")).build()?;

    if let Some(license) = licensing.load_and_validate()? {
        println!(
            "Existing {} license is valid for {}",
            if license.trial { "trial" } else { "full" },
            license.issued_to.email
        );
        return Ok(());
    }

    let request = licensing.request_activation(ActivationMethod::Online)?;
    println!("Open this URL to activate:\n{}\n", request.browser_url);

    let license = loop {
        thread::sleep(Duration::from_secs(2));
        // Stores the license once it lands.
        match licensing.complete_activation(&request) {
            Ok(Some(license)) => break license,
            Ok(None) => println!("Waiting for activation..."),
            // Worth retrying: the API was unreachable, busy or rate limiting.
            Err(moonbase::Error::Api(error)) => println!("Still waiting ({error})"),
            Err(error) => return Err(error),
        }
    };

    println!("Stored license for {}", license.issued_to.email);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
