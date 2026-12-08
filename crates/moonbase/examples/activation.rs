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

/// The demo store's license keys, as `/api/key/jwks/licenses` serves them.
const DEMO_KEY_SET: &str = concat!(
    r#"{"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"JGt2M01K8JHFG0jFnNo6Wwn2w7MkqWXYj9p1tHayHoI","#,
    r#""n":"utOqeUiPMgYjAwQ53CyKhJSqojr2bejce0CshQi9Hd8mNZbkoROxoS56eIzehFSlX4YwHnF47AR1-fPOe7Q33Cgzd6"#,
    r#"d9xqksiMH7sWK2mADIlB66vZdWuk3Me0UMB22Biy1RQbSRMivu79MxCofsympoL_5CFjJLd1u37kxjuRWVLjJS84Rr3L2W7R"#,
    r#"7Exnno_giC-L_Dv711mjgstmtlAQm5ZINvFvoLA1eFTDs6nlCs3dpJSiq3fsBUMT9FtudzS5As54jeT_8MB66fJJ0A1LQ_v5"#,
    r#"CW8ACQYseFSIoOKErD3xU7QLIJERUn--6CVMPvZo67jVbTY-GCXYfW4gGVZQ"#,
    r#"","e":"AQAB"}]}"#,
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
