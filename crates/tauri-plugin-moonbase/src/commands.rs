//! The commands the frontend invokes as `plugin:moonbase|<name>`. Every one runs on
//! the blocking pool: the controller can wait on the license file's lock, which
//! another process may hold for a whole network check, and that must never block
//! the main thread.

use std::collections::BTreeMap;
use std::iter;
use std::time::{Duration, SystemTime};

use moonbase::{ActivationMethod, Activity, ActivityValue, DownloadTarget};
use serde::de::IntoDeserializer;
use serde::{Deserialize, Deserializer};
use tauri::{AppHandle, Runtime, command};

use crate::MoonbaseExt as _;
use crate::controller::Moonbase;
use crate::error::{Error, Result};
use crate::models::{DeviceInfo, LicenseState, UpdateInfo};
use crate::ui::{Screen, UiOpened};

async fn blocking<R: Runtime, T: Send + 'static>(
    moonbase: &Moonbase<R>,
    work: impl FnOnce(Moonbase<R>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let moonbase = moonbase.clone();
    tauri::async_runtime::spawn_blocking(move || work(moonbase))
        .await
        .map_err(|error| Error::Internal(format!("The licensing worker stopped: {error}")))?
}

#[command]
pub(crate) async fn state<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| Ok(moonbase.state())).await
}

#[command]
pub(crate) async fn activate<R: Runtime>(app: AppHandle<R>, offline: Option<bool>) -> Result<LicenseState> {
    let method = if offline.unwrap_or(false) { ActivationMethod::Offline } else { ActivationMethod::Online };
    blocking(app.moonbase(), move |moonbase| moonbase.activate(method)).await
}

#[command]
pub(crate) async fn cancel_activation<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| Ok(moonbase.cancel_activation())).await
}

#[command]
pub(crate) async fn refresh<R: Runtime>(app: AppHandle<R>, force: Option<bool>) -> Result<LicenseState> {
    blocking(app.moonbase(), move |moonbase| moonbase.refresh(force.unwrap_or(true))).await
}

#[command]
pub(crate) async fn deactivate<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| moonbase.deactivate()).await
}

#[command]
pub(crate) async fn forget<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| Ok(moonbase.forget())).await
}

#[command]
pub(crate) async fn device_token<R: Runtime>(app: AppHandle<R>) -> Result<String> {
    blocking(app.moonbase(), |moonbase| moonbase.device_token()).await
}

#[command]
pub(crate) async fn activate_offline<R: Runtime>(app: AppHandle<R>, license_file: String) -> Result<LicenseState> {
    blocking(app.moonbase(), move |moonbase| moonbase.activate_offline(&license_file)).await
}

#[command]
pub(crate) async fn dismiss_error<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| Ok(moonbase.dismiss_error())).await
}

#[command]
pub(crate) async fn device<R: Runtime>(app: AppHandle<R>) -> Result<DeviceInfo> {
    blocking(app.moonbase(), |moonbase| Ok(moonbase.device())).await
}

#[command]
pub(crate) async fn check_update<R: Runtime>(app: AppHandle<R>) -> Result<UpdateInfo> {
    blocking(app.moonbase(), |moonbase| moonbase.check_update()).await
}

#[command]
pub(crate) async fn update_download_url<R: Runtime>(app: AppHandle<R>) -> Result<DownloadTarget> {
    blocking(app.moonbase(), |moonbase| moonbase.update_download_url()).await
}

#[command]
pub(crate) async fn present<R: Runtime>(app: AppHandle<R>, screen: Option<Screen>) -> Result<()> {
    blocking(app.moonbase(), move |moonbase| moonbase.present(screen)).await
}

#[command]
pub(crate) async fn close_ui<R: Runtime>(app: AppHandle<R>) -> Result<()> {
    blocking(app.moonbase(), |moonbase| moonbase.close_ui()).await
}

#[command]
pub(crate) async fn ui_ready<R: Runtime>(app: AppHandle<R>, height: f64) -> Result<UiOpened> {
    blocking(app.moonbase(), move |moonbase| moonbase.ui_ready(height)).await
}

#[command]
pub(crate) async fn ui_resize<R: Runtime>(app: AppHandle<R>, height: f64) -> Result<()> {
    blocking(app.moonbase(), move |moonbase| moonbase.ui_resize(height)).await
}

#[command]
pub(crate) async fn save_machine_file<R: Runtime>(app: AppHandle<R>) -> Result<Option<String>> {
    blocking(app.moonbase(), |moonbase| {
        moonbase.save_machine_file().map(|path| path.map(|path| path.display().to_string()))
    })
    .await
}

#[command]
pub(crate) async fn download_update<R: Runtime>(app: AppHandle<R>) -> Result<()> {
    blocking(app.moonbase(), |moonbase| moonbase.download_update()).await
}

#[command]
pub(crate) async fn reveal_update<R: Runtime>(app: AppHandle<R>) -> Result<()> {
    blocking(app.moonbase(), |moonbase| moonbase.reveal_update()).await
}

#[command]
pub(crate) async fn skip_update<R: Runtime>(app: AppHandle<R>, version: String) -> Result<()> {
    blocking(app.moonbase(), move |moonbase| moonbase.skip_update(&version)).await
}

#[command]
pub(crate) async fn open_link<R: Runtime>(app: AppHandle<R>, url: String) -> Result<()> {
    blocking(app.moonbase(), move |moonbase| moonbase.open_link(&url)).await
}

#[command]
pub(crate) async fn load_add_ons<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| moonbase.load_add_ons()).await
}

#[command]
pub(crate) async fn refresh_add_ons<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| moonbase.refresh_add_ons()).await
}

#[command]
pub(crate) async fn activate_sub_product<R: Runtime>(app: AppHandle<R>, id: String) -> Result<LicenseState> {
    blocking(app.moonbase(), move |moonbase| moonbase.activate_sub_product(&id)).await
}

#[command]
pub(crate) async fn request_sub_product_trial<R: Runtime>(app: AppHandle<R>, id: String) -> Result<LicenseState> {
    blocking(app.moonbase(), move |moonbase| moonbase.request_sub_product_trial(&id)).await
}

#[command]
pub(crate) async fn buy_sub_product<R: Runtime>(app: AppHandle<R>, id: String) -> Result<()> {
    blocking(app.moonbase(), move |moonbase| moonbase.buy_sub_product(&id)).await
}

#[command]
pub(crate) async fn upgrade_license<R: Runtime>(app: AppHandle<R>) -> Result<LicenseState> {
    blocking(app.moonbase(), |moonbase| moonbase.upgrade_license()).await
}

/// The third argument of the frontend's `recordActivity`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordActivityOptions {
    /// Absent for this product, `null` for none, or another product's id.
    #[serde(default, deserialize_with = "given")]
    product_id: Option<Option<String>>,
    /// As `Date.toISOString()` writes it.
    #[serde(default, deserialize_with = "precise_time")]
    occurred_at: Option<SystemTime>,
    #[serde(default)]
    id: Option<String>,
}

/// Tells a key given as `null` (`Some(None)`) from one left out (`None`, by
/// `#[serde(default)]`).
fn given<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

/// A time as `Date.toISOString()` writes it, keeping the milliseconds that the
/// license file's timestamps, read to the second, leave out.
fn precise_time<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<SystemTime>, D::Error> {
    let Some(text) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    // Checks the whole of it, the fraction included, and reads it to the second.
    let second = moonbase::serde_iso8601::deserialize(IntoDeserializer::<D::Error>::into_deserializer(text.as_str()))?;
    let fraction = text.get(19..).and_then(|rest| rest.strip_prefix('.')).unwrap_or("").trim_end_matches('Z');
    let nanos =
        fraction.bytes().chain(iter::repeat(b'0')).take(9).fold(0, |nanos, digit| nanos * 10 + u64::from(digit - b'0'));
    Ok(Some(second + Duration::from_nanos(nanos)))
}

/// The activity the frontend described. A property given as `null` is left out.
fn activity_from(
    name: String,
    properties: Option<BTreeMap<String, Option<ActivityValue>>>,
    options: Option<RecordActivityOptions>,
) -> Activity {
    let mut activity = Activity::new(name);
    for (key, value) in properties.unwrap_or_default() {
        if let Some(value) = value {
            activity = activity.property(key, value);
        }
    }
    let options = options.unwrap_or_default();
    match options.product_id {
        None => {}
        Some(None) => activity = activity.without_product(),
        Some(Some(product_id)) => activity = activity.product(product_id),
    }
    if let Some(when) = options.occurred_at {
        activity = activity.occurred_at(when);
    }
    if let Some(id) = options.id {
        activity = activity.id(id);
    }
    activity
}

#[command]
pub(crate) async fn record_activity<R: Runtime>(
    app: AppHandle<R>,
    name: String,
    properties: Option<BTreeMap<String, Option<ActivityValue>>>,
    options: Option<RecordActivityOptions>,
) -> Result<bool> {
    let activity = activity_from(name, properties, options);
    blocking(app.moonbase(), move |moonbase| moonbase.record_activity(activity)).await
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use serde_json::json;

    use super::*;

    fn from_frontend(properties: serde_json::Value, options: serde_json::Value) -> Activity {
        activity_from(
            "exported_mix".into(),
            serde_json::from_value(properties).unwrap(),
            serde_json::from_value(options).unwrap(),
        )
    }

    #[test]
    fn reads_the_activity_the_frontend_describes() {
        assert_eq!(from_frontend(json!(null), json!(null)), Activity::new("exported_mix"));
        assert_eq!(
            from_frontend(
                json!({"format": "wav", "tracks": 12, "gain": 0.5, "normalized": true, "note": null}),
                json!({"productId": "expansion", "occurredAt": "2026-11-08T10:00:00.000Z", "id": "evt-1"}),
            ),
            Activity::new("exported_mix")
                .property("format", "wav")
                .property("tracks", 12)
                .property("gain", 0.5)
                .property("normalized", true)
                .product("expansion")
                .occurred_at(UNIX_EPOCH + Duration::from_secs(1_794_132_000))
                .id("evt-1")
        );
    }

    #[test]
    fn keeps_the_milliseconds_of_when_it_happened() {
        let at = |occurred_at: serde_json::Value| from_frontend(json!(null), json!({"occurredAt": occurred_at}));

        assert_eq!(
            at(json!("2026-11-08T10:00:00.250Z")),
            Activity::new("exported_mix").occurred_at(UNIX_EPOCH + Duration::from_millis(1_794_132_000_250))
        );
        assert_eq!(
            at(json!("1969-12-31T23:59:59.250Z")),
            Activity::new("exported_mix").occurred_at(UNIX_EPOCH - Duration::from_millis(750))
        );
        assert_eq!(at(json!(null)), Activity::new("exported_mix"));
        for unreadable in ["2026-11-08T10:00:00.Z", "2026-11-08T10:00:00.25x", "2026-11-08"] {
            let options: Result<RecordActivityOptions, _> = serde_json::from_value(json!({"occurredAt": unreadable}));
            assert!(options.is_err(), "{unreadable}");
        }
    }

    #[test]
    fn a_null_product_means_none_and_a_missing_one_this_product() {
        assert_eq!(
            from_frontend(json!({}), json!({"productId": null})),
            Activity::new("exported_mix").without_product()
        );
        assert_eq!(from_frontend(json!({}), json!({})), Activity::new("exported_mix"));
    }

    #[test]
    fn refuses_a_property_nothing_could_match_on() {
        let properties: Result<Option<BTreeMap<String, Option<ActivityValue>>>, _> =
            serde_json::from_value(json!({"tracks": [1, 2]}));
        assert!(properties.is_err());
    }
}
