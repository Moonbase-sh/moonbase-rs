//! Recording what the customer does, for segments in Moonbase to match on.

mod common;

use std::time::Duration;

use common::*;
use moonbase::{
    Activity, ActivitySkipReason, ActivityValue, Error, HttpRequest, HttpResponse, License, Method, RecordedActivities,
    SkippedActivity,
};
use serde_json::{Value, json};

const NIL_GUID: &str = "00000000-0000-0000-0000-000000000000";

/// A fixture holding a stored license, as after an activation.
fn licensed(claims: Value, responses: impl IntoIterator<Item = HttpResponse>) -> (Fixture, License) {
    let fixture = fixture(responses);
    let license = fixture.licensing.validate_token_local(&make_token(&claims)).unwrap();
    fixture.store.store_local_license(&license).unwrap();
    (fixture, license)
}

fn recorded(count: usize) -> HttpResponse {
    ok(format!(r#"{{"recorded":{count},"skipped":[]}}"#))
}

fn body(request: &HttpRequest) -> Value {
    serde_json::from_str(&request.body).expect("the body is JSON")
}

fn bodies(fixture: &Fixture) -> Vec<Value> {
    fixture.transport.requests().iter().map(body).collect()
}

fn api_error(error: Error) -> moonbase::ApiError {
    match error {
        Error::Api(api) => api,
        other => panic!("expected an API error, got {other:?}"),
    }
}

#[test]
fn records_the_activity_for_the_stored_licenses_customer_about_the_configured_product() {
    let (fixture, license) = licensed(claims(), [recorded(1)]);

    let recorded = fixture
        .licensing
        .record_activity(
            Activity::new("enabled_feature")
                .property("feature", "sidechain")
                .property("presets", 3)
                .property("ratio", 0.5)
                .property("beta", true)
                .property("note", ""),
        )
        .unwrap();

    assert!(recorded);
    let requests = fixture.transport.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "https://demo.moonbase.sh/api/customer/activities");
    assert_eq!(request.headers["Authorization"], format!("LicenseToken {}", license.token));
    assert_eq!(request.headers["Content-Type"], "application/json");
    assert_eq!(request.headers["x-mb-client"], format!("tauri-plugin-moonbase/9.9 moonbase-rs/{}", moonbase::VERSION));
    assert!(request.headers["User-Agent"].contains("tauri-plugin-moonbase/9.9"));
    // Only license requests name the keys the app holds.
    assert!(!request.headers.contains_key("x-mb-signing-keys"));
    assert_eq!(
        body(request),
        json!({"activities": [{
            "name": "enabled_feature",
            "productId": "demo-app",
            "properties": {"feature": "sidechain", "presets": 3, "ratio": 0.5, "beta": true},
        }]})
    );
    // An integer goes out as one.
    assert!(request.body.contains(r#""presets":3,"#), "{}", request.body);
}

#[test]
fn takes_another_product_or_none_and_when_it_happened() {
    let (fixture, _) = licensed(claims(), (0..4).map(|_| recorded(1)));
    let at = iso("2026-11-08T10:00:00Z") + Duration::from_millis(250);

    let licensing = &fixture.licensing;
    licensing.record_activity(Activity::new("opened_preset").product("expansion").occurred_at(at).id("evt-1")).unwrap();
    licensing.record_activity(Activity::new("opened_app").without_product()).unwrap();
    licensing.record_activity("opened_app").unwrap();
    // Left out when empty, as a missing one.
    licensing.record_activity(Activity::new("opened_app").product("").id("")).unwrap();

    assert_eq!(
        bodies(&fixture),
        [
            json!({"activities": [{
                "name": "opened_preset",
                "productId": "expansion",
                "occurredAt": "2026-11-08T10:00:00.250Z",
                "id": "evt-1",
            }]}),
            json!({"activities": [{"name": "opened_app"}]}),
            json!({"activities": [{"name": "opened_app", "productId": "demo-app"}]}),
            json!({"activities": [{"name": "opened_app"}]}),
        ]
    );
}

#[test]
fn says_false_when_moonbase_skipped_the_activity() {
    let (fixture, _) = licensed(claims(), [ok(r#"{"recorded":0,"skipped":[{"index":0,"reason":"ProductNotFound"}]}"#)]);

    assert!(!fixture.licensing.record_activity(Activity::new("enabled_feature").product("gone")).unwrap());
}

#[test]
fn needs_a_stored_license_and_asks_nothing_without_one() {
    let fixture = fixture([]);

    let error = fixture.licensing.record_activity("enabled_feature").unwrap_err();

    assert!(matches!(error, Error::NoEligibleLicense(_)), "{error:?}");
    assert_eq!(fixture.transport.request_count(), 0);
}

#[test]
fn has_no_customer_to_record_for_on_a_trial_started_without_an_account() {
    let (fixture, _) = licensed(with(with(claims(), "trial", json!(true)), "u:id", json!(NIL_GUID)), []);

    let error = fixture.licensing.record_activity("enabled_feature").unwrap_err();

    assert!(matches!(error, Error::NoEligibleLicense(_)), "{error:?}");
    assert_eq!(fixture.transport.request_count(), 0);
}

#[test]
fn records_for_a_trial_with_an_account() {
    let (fixture, _) = licensed(with(claims(), "trial", json!(true)), [recorded(1)]);

    assert!(fixture.licensing.record_activity("opened_app").unwrap());
}

#[test]
fn a_refused_activity_is_an_api_error_with_the_servers_detail_and_keeps_the_license() {
    let (fixture, license) = licensed(
        claims(),
        [HttpResponse::new(
            400,
            r##"{"title":"Invalid activity","status":400,"detail":"Activity 0: '#nope' is not a valid activity name"}"##,
        )],
    );

    let error = fixture.licensing.record_activity("#nope").unwrap_err();

    assert!(!error.is_license_rejection());
    let api = api_error(error);
    assert_eq!(api.status_code(), 400);
    assert_eq!(api.title(), "Invalid activity");
    assert_eq!(api.detail(), "Activity 0: '#nope' is not a valid activity name");
    assert_eq!(fixture.store.load_local_license().unwrap().map(|stored| stored.token), Some(license.token));
}

#[test]
fn a_refused_token_and_the_daily_limit_are_api_errors() {
    let (fixture, _) = licensed(
        claims(),
        [
            HttpResponse::new(401, ""),
            HttpResponse::new(
                429,
                r#"{"title":"Daily activity limit reached","status":429,"detail":"This account has reached its daily limit"}"#,
            )
            .with_header("Retry-After", "60"),
        ],
    );

    let refused = api_error(fixture.licensing.record_activity("enabled_feature").unwrap_err());
    assert_eq!(refused.status_code(), 401);

    let limited = api_error(fixture.licensing.record_activity("enabled_feature").unwrap_err());
    assert_eq!(limited.status_code(), 429);
    assert_eq!(limited.title(), "Daily activity limit reached");
    assert_eq!(limited.retry_after(), Some(Duration::from_secs(60)));
}

#[test]
fn a_closed_store_is_store_closed() {
    let (fixture, _) = licensed(
        claims(),
        [HttpResponse::new(
            410,
            r#"{"title":"Store closed","detail":"This store has closed","errorType":"StoreClosed"}"#,
        )],
    );

    let error = fixture.licensing.record_activity("enabled_feature").unwrap_err();

    assert!(matches!(error, Error::StoreClosed(_)), "{error:?}");
}

#[test]
fn an_unreachable_api_is_an_api_error_without_a_status() {
    let (fixture, _) = licensed(claims(), []);

    assert_eq!(api_error(fixture.licensing.record_activity("enabled_feature").unwrap_err()).status_code(), 0);
}

#[test]
fn records_several_at_once_with_the_token_given() {
    let fixture = fixture([ok(
        r#"{"recorded":1,"skipped":[{"index":1,"reason":"OccurredAtOutOfRange"},{"index":2,"reason":"SomethingNew"}]}"#,
    )]);

    let result = fixture
        .licensing
        .activities()
        .record(
            &[
                Activity::new("opened_app").id("evt-1").occurred_at(iso("2026-11-07T09:00:00Z")),
                Activity::new("exported_mix").property("format", "wav").id("evt-2"),
                Activity::new("opened_preset").product("gone"),
            ],
            "trial-token",
        )
        .unwrap();

    assert_eq!(
        result,
        RecordedActivities {
            recorded: 1,
            skipped: vec![
                SkippedActivity { index: 1, reason: ActivitySkipReason::OccurredAtOutOfRange },
                SkippedActivity { index: 2, reason: ActivitySkipReason::Other("SomethingNew".into()) },
            ],
        }
    );
    assert_eq!(result.skipped[1].reason.to_string(), "SomethingNew");
    let request = &fixture.transport.requests()[0];
    assert_eq!(request.headers["Authorization"], "LicenseToken trial-token");
    assert_eq!(
        body(request),
        json!({"activities": [
            {"name": "opened_app", "productId": "demo-app", "occurredAt": "2026-11-07T09:00:00.000Z", "id": "evt-1"},
            {"name": "exported_mix", "productId": "demo-app", "properties": {"format": "wav"}, "id": "evt-2"},
            {"name": "opened_preset", "productId": "gone"},
        ]})
    );
}

#[test]
fn reads_an_answer_without_skipped_ones_and_refuses_one_it_cannot_read() {
    let fixture = fixture([ok(r#"{"recorded":2}"#), ok("<html>ok</html>")]);
    let activities = fixture.licensing.activities();

    assert_eq!(
        activities.record(&["opened_app".into()], "token").unwrap(),
        RecordedActivities { recorded: 2, skipped: vec![] }
    );
    // A captive portal or proxy answered in the API's place.
    assert_eq!(api_error(activities.record(&["opened_app".into()], "token").unwrap_err()).status_code(), 200);
}

#[test]
fn leaves_out_values_json_cannot_write_and_sends_numbers_as_written() {
    // Past what an i64 holds, an integer goes as its digits: a float would round them.
    let fixture = fixture([recorded(2)]);

    fixture
        .licensing
        .activities()
        .record(
            &[
                Activity::new("measured")
                    .property("nan", f64::NAN)
                    .property("infinite", f32::INFINITY)
                    .property("count", 7usize)
                    .property("negative", -2i8)
                    .property("tenth", 0.1f32)
                    .property("huge", u64::MAX),
                Activity::new("noted").property("note", ""),
            ],
            "token",
        )
        .unwrap();

    assert_eq!(
        bodies(&fixture)[0],
        json!({"activities": [
            {
                "name": "measured",
                "productId": "demo-app",
                "properties": {"count": 7, "negative": -2, "tenth": 0.1, "huge": "18446744073709551615"},
            },
            {"name": "noted", "productId": "demo-app"},
        ]})
    );
}

#[test]
fn property_values_read_from_json_keep_their_kind() {
    let read = |text: &str| serde_json::from_str::<ActivityValue>(text);

    assert_eq!(read(r#""wav""#).unwrap(), ActivityValue::String("wav".into()));
    assert_eq!(read("3").unwrap(), ActivityValue::Integer(3));
    assert_eq!(read("-3").unwrap(), ActivityValue::Integer(-3));
    assert_eq!(read("0.5").unwrap(), ActivityValue::Float(0.5));
    assert_eq!(read("18446744073709551615").unwrap(), ActivityValue::Float(u64::MAX as f64));
    assert_eq!(read("true").unwrap(), ActivityValue::Bool(true));
    // Nothing could match on an object or a list.
    assert!(read("[1]").is_err());
    assert!(read(r#"{"a":1}"#).is_err());
}
