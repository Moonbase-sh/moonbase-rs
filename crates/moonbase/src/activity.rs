//! The activity endpoint (`/api/customer/activities`): what the customer who owns a
//! license does in the app, such as `enabled_feature`, for segments in Moonbase to
//! match on. Authenticates with the license token through the
//! `Authorization: LicenseToken <jwt>` scheme, so the activities are recorded for the
//! customer the license or trial belongs to.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::client::{build_request, default_headers, endpoint_path, error_for_activity_problem};
use crate::error::{ApiError, Error, Result};
use crate::http::{HttpTransport, Method};
use crate::time::format_iso8601_utc_millis;
use crate::types::LicensingOptions;

/// The value of an activity's property: text, a number or a boolean. Moonbase keeps
/// each as text (`wav`, `3`, `0.5`, `true`) for segments to match on.
///
/// Make one from a string, an integer, a float or a `bool` with `into()`. Empty text,
/// and a float that isn't finite, which JSON can't write, are left out of what is
/// sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ActivityValue {
    String(String),
    /// Sent as written, so `3` reaches Moonbase as `3` and never `3.0`.
    Integer(i64),
    Float(f64),
    Bool(bool),
}

impl ActivityValue {
    /// Whether it goes out at all: Moonbase reads empty text as no value, and JSON
    /// has no way to write a float that isn't finite.
    fn is_sent(&self) -> bool {
        match self {
            Self::String(text) => !text.is_empty(),
            Self::Float(number) => number.is_finite(),
            Self::Integer(_) | Self::Bool(_) => true,
        }
    }
}

impl From<String> for ActivityValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for ActivityValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<&String> for ActivityValue {
    fn from(value: &String) -> Self {
        Self::String(value.clone())
    }
}

impl From<bool> for ActivityValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for ActivityValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<f32> for ActivityValue {
    fn from(value: f32) -> Self {
        // Widened through its shortest text, so 0.1f32 goes out as 0.1 rather than
        // the 0.10000000149011612 that widening the bits gives.
        Self::Float(value.to_string().parse().unwrap_or(f64::from(value)))
    }
}

macro_rules! from_integer {
    ($($integer:ty),*) => {$(
        impl From<$integer> for ActivityValue {
            fn from(value: $integer) -> Self {
                Self::Integer(i64::from(value))
            }
        }
    )*};
}

from_integer!(i8, i16, i32, i64, u8, u16, u32);

macro_rules! from_wide_integer {
    ($($integer:ty),*) => {$(
        impl From<$integer> for ActivityValue {
            /// An integer, or its digits as text beyond what an `i64` holds. Moonbase
            /// keeps every value as text, so the digits reach it exactly, where a float
            /// would round them.
            fn from(value: $integer) -> Self {
                i64::try_from(value).map_or_else(|_| Self::String(value.to_string()), Self::Integer)
            }
        }
    )*};
}

from_wide_integer!(isize, u64, usize);

/// Which product an activity is about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum ActivityProduct {
    /// The product the SDK is configured for.
    #[default]
    Configured,
    Other(String),
    Without,
}

/// Something the customer did in the app, such as `enabled_feature`, for segments in
/// Moonbase to match on. Record it with
/// [`Licensing::record_activity`](crate::Licensing::record_activity).
///
/// ```
/// use moonbase::Activity;
///
/// let activity = Activity::new("exported_mix")
///     .property("format", "wav")
///     .property("tracks", 12)
///     .property("normalized", true);
/// ```
///
/// Moonbase refuses a request holding an activity that breaks these rules, and records
/// none of it:
///
/// - The name is 1 to 64 letters, digits, spaces and `_ . : -`, starting with a letter
///   or digit. It is case-sensitive: `exported_mix` and `Exported_Mix` are two
///   activities.
/// - At most 25 properties, each keyed by 1 to 64 letters, digits and `_ . : -`, with
///   no spaces, starting with a letter, digit or `_`. Text values are at most 500
///   characters.
/// - An [`id`](Self::id) is at most 200 characters.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct Activity {
    name: String,
    properties: BTreeMap<String, ActivityValue>,
    product: ActivityProduct,
    occurred_at: Option<SystemTime>,
    id: Option<String>,
}

impl Activity {
    /// An activity called `name`, about the product the SDK is configured for, that
    /// happened when Moonbase receives it.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            properties: BTreeMap::new(),
            product: ActivityProduct::Configured,
            occurred_at: None,
            id: None,
        }
    }

    /// Add a detail, such as the feature that was turned on. A key given twice keeps
    /// the last value.
    pub fn property(mut self, key: impl Into<String>, value: impl Into<ActivityValue>) -> Self {
        self.properties.insert(key.into(), value.into());
        self
    }

    /// About another of the account's products, by its product id, rather than the
    /// one the SDK is configured for. Moonbase skips an activity about a product the
    /// account doesn't have ([`ActivitySkipReason::ProductNotFound`]).
    pub fn product(mut self, product_id: impl Into<String>) -> Self {
        self.product = ActivityProduct::Other(product_id.into());
        self
    }

    /// About no product in particular.
    pub fn without_product(mut self) -> Self {
        self.product = ActivityProduct::Without;
        self
    }

    /// When it happened, for an activity the app kept while it was offline: at most 7
    /// days ago, and a few minutes ahead counts as now. Moonbase skips one outside
    /// that ([`ActivitySkipReason::OccurredAtOutOfRange`]). Without it, the activity
    /// happened when Moonbase receives it.
    pub fn occurred_at(mut self, when: SystemTime) -> Self {
        self.occurred_at = Some(when);
        self
    }

    /// Your own id for it, at most 200 characters. Moonbase records an id it has seen
    /// from this customer once, so sending it again after a failed request is safe.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
}

impl From<&str> for Activity {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

impl From<String> for Activity {
    fn from(name: String) -> Self {
        Self::new(name)
    }
}

#[derive(Serialize)]
struct RecordBody<'a> {
    activities: Vec<ActivityBody<'a>>,
}

/// An activity as the API takes it. Whatever would carry no value is left out, as
/// the other Moonbase SDKs leave it out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityBody<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    product_id: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    properties: BTreeMap<&'a str, &'a ActivityValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    occurred_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
}

impl<'a> ActivityBody<'a> {
    fn new(activity: &'a Activity, configured_product: &'a str) -> Self {
        let product_id = match &activity.product {
            ActivityProduct::Configured => Some(configured_product),
            ActivityProduct::Other(product_id) => Some(product_id.as_str()),
            ActivityProduct::Without => None,
        };
        Self {
            name: &activity.name,
            product_id: product_id.filter(|product_id| !product_id.is_empty()),
            properties: activity
                .properties
                .iter()
                .filter(|(_, value)| value.is_sent())
                .map(|(key, value)| (key.as_str(), value))
                .collect(),
            occurred_at: activity.occurred_at.map(format_iso8601_utc_millis),
            id: activity.id.as_deref().filter(|id| !id.is_empty()),
        }
    }
}

/// What Moonbase did with a batch of activities.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedActivities {
    /// How many it recorded.
    pub recorded: usize,
    /// The ones it skipped while recording the rest.
    #[serde(default)]
    pub skipped: Vec<SkippedActivity>,
}

/// An activity Moonbase skipped while recording the rest of its batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedActivity {
    /// Its position in the list sent.
    pub index: usize,
    pub reason: ActivitySkipReason,
}

/// Why Moonbase skipped an activity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum ActivitySkipReason {
    /// It is about a product the account doesn't have.
    ProductNotFound,
    /// It happened more than 7 days ago, or too far ahead of now.
    OccurredAtOutOfRange,
    /// The customer the license belongs to is not one of the account's.
    CustomerNotFound,
    /// A reason this version of the SDK doesn't know, as Moonbase gave it.
    Other(String),
}

impl ActivitySkipReason {
    /// The reason as Moonbase names it.
    pub fn as_str(&self) -> &str {
        match self {
            Self::ProductNotFound => "ProductNotFound",
            Self::OccurredAtOutOfRange => "OccurredAtOutOfRange",
            Self::CustomerNotFound => "CustomerNotFound",
            Self::Other(reason) => reason,
        }
    }
}

impl From<String> for ActivitySkipReason {
    fn from(reason: String) -> Self {
        match reason.as_str() {
            "ProductNotFound" => Self::ProductNotFound,
            "OccurredAtOutOfRange" => Self::OccurredAtOutOfRange,
            "CustomerNotFound" => Self::CustomerNotFound,
            _ => Self::Other(reason),
        }
    }
}

impl From<ActivitySkipReason> for String {
    fn from(reason: ActivitySkipReason) -> Self {
        match reason {
            ActivitySkipReason::Other(reason) => reason,
            known => known.as_str().to_owned(),
        }
    }
}

impl fmt::Display for ActivitySkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Client for the activity endpoint. Most apps record one activity at a time with
/// [`Licensing::record_activity`](crate::Licensing::record_activity); this records a
/// batch, such as the activities an app kept while it was offline.
#[derive(Clone)]
pub struct ActivityClient {
    options: Arc<LicensingOptions>,
    transport: Arc<dyn HttpTransport>,
}

impl ActivityClient {
    pub fn new(options: LicensingOptions, transport: Arc<dyn HttpTransport>) -> Self {
        Self { options: Arc::new(options), transport }
    }

    /// Record 1 to 25 activities for the customer `license_token` belongs to.
    ///
    /// Moonbase checks the whole batch before it records any of it. An activity that
    /// breaks the rules on [`Activity`] fails the request with an [`Error::Api`] of
    /// status 400, whose [`detail`](ApiError::detail) names the problem, and nothing
    /// is recorded. One about a product the account doesn't have, or that happened
    /// more than 7 days ago, is skipped and listed in the result, and the rest are
    /// recorded.
    ///
    /// Every failure is an [`Error::Api`] carrying the status (401 for a token
    /// Moonbase can't use, 429 once the account has reached its daily limit of
    /// activities), or [`Error::StoreClosed`]. None of them says anything about the
    /// license, so none is a reason to delete it.
    pub fn record(&self, activities: &[Activity], license_token: &str) -> Result<RecordedActivities> {
        let body = RecordBody {
            activities: activities
                .iter()
                .map(|activity| ActivityBody::new(activity, &self.options.product_id))
                .collect(),
        };
        let body = serde_json::to_string(&body)
            .map_err(|error| Error::Configuration(format!("Could not write the activities: {error}")))?;

        let mut headers = default_headers(&self.options, Some("application/json"));
        if !license_token.is_empty() {
            headers.insert("Authorization".into(), format!("LicenseToken {license_token}"));
        }
        let url = endpoint_path(&self.options, "/api/customer/activities");
        let response = self.transport.send(&build_request(&self.options, Method::Post, url, headers, body))?;
        if !response.is_success() {
            return Err(error_for_activity_problem(&response));
        }
        serde_json::from_str(&response.body).map_err(|error| {
            Error::from(ApiError::new(response.status, format!("Could not parse the activities response: {error}")))
        })
    }
}

impl fmt::Debug for ActivityClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActivityClient").field("endpoint", &self.options.endpoint).finish_non_exhaustive()
    }
}
