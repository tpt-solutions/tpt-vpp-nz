// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use vpp_adapter::sim::SimBattery;
use vpp_core::fixtures;
use vpp_orchestrator::{CycleConfig, Orchestrator};
use vpp_store::sqlite::SqliteStore;

use super::*;

const TOKEN: &str = "test-token-0123456789";

fn state_with_device() -> ApiState<SqliteStore> {
    let mut orch = Orchestrator::new(
        SqliteStore::open_in_memory().unwrap(),
        CycleConfig::default(),
    );
    orch.store().save_policy(&fixtures::policy()).unwrap();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    orch.register(
        Box::new(SimBattery::new(fixtures::battery())),
        fixtures::policy(),
        Some(fixtures::icp()),
        fixtures::now(),
    )
    .unwrap();
    ApiState::new(Arc::new(Mutex::new(orch)), TOKEN).unwrap()
}

fn get(state: &ApiState<SqliteStore>, path: &str) -> Response {
    handle(state, &request("GET", path, Some(TOKEN), &[]))
}

fn send(state: &ApiState<SqliteStore>, method: &str, path: &str, body: &Value) -> Response {
    handle(
        state,
        &request(method, path, Some(TOKEN), body.to_string().as_bytes()),
    )
}

fn request(method: &str, path: &str, token: Option<&str>, body: &[u8]) -> Request {
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization: token.map(|t| format!("Bearer {t}")),
        body: body.to_vec(),
    }
}

fn device_path() -> String {
    format!("/v1/devices/{}", fixtures::device_id())
}

#[test]
fn health_needs_no_token() {
    let state = state_with_device();
    let r = handle(&state, &request("GET", "/v1/health", None, &[]));
    assert_eq!(r.status, 200);
    assert_eq!(r.body["status"], "ok");
}

#[test]
fn every_other_route_requires_the_bearer_token() {
    let state = state_with_device();
    for token in [None, Some("wrong"), Some("test-token-0123456789x")] {
        let r = handle(&state, &request("GET", "/v1/devices", token, &[]));
        assert_eq!(r.status, 401, "token {token:?}");
    }
    let r = handle(&state, &request("GET", "/v1/devices", Some(TOKEN), &[]));
    assert_eq!(r.status, 200);
}

#[test]
fn empty_token_is_refused_at_construction() {
    let orch = Orchestrator::new(
        SqliteStore::open_in_memory().unwrap(),
        CycleConfig::default(),
    );
    assert!(ApiState::new(Arc::new(Mutex::new(orch)), "").is_err());
}

#[test]
fn lists_devices_and_telemetry_after_a_cycle() {
    let state = state_with_device();
    assert_eq!(
        get(&state, &format!("{}/telemetry", device_path())).status,
        404
    );

    state
        .orchestrator
        .lock()
        .unwrap()
        .run_cycle(fixtures::now());

    let devices = get(&state, "/v1/devices");
    assert_eq!(devices.body.as_array().unwrap().len(), 1);
    let telemetry = get(&state, &format!("{}/telemetry", device_path()));
    assert_eq!(telemetry.status, 200);
    assert_eq!(telemetry.body["soc_percent"], 40.0);
}

#[test]
fn audit_is_listed_verified_explained_and_replayed() {
    let state = state_with_device();
    state
        .orchestrator
        .lock()
        .unwrap()
        .run_cycle(fixtures::now());

    let audit = get(&state, &format!("{}/audit?limit=5", device_path()));
    let entries = audit.body.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["has_replay_inputs"], true);
    let event_id = entries[0]["event"]["event_id"].as_str().unwrap().to_owned();

    let verify = get(&state, "/v1/audit/verify");
    assert_eq!(verify.body["intact"], true);
    assert_eq!(verify.body["entries"], 1);

    let explain = get(&state, &format!("/v1/audit/{event_id}/explain"));
    assert!(explain.body["explanation"]
        .as_str()
        .unwrap()
        .contains("set the charge rate"));

    let replay = send(
        &state,
        "POST",
        &format!("/v1/audit/{event_id}/replay"),
        &Value::Null,
    );
    assert_eq!(replay.body["matches"], true);
}

#[test]
fn audit_limit_is_validated() {
    let state = state_with_device();
    assert_eq!(
        get(&state, &format!("{}/audit?limit=0", device_path())).status,
        400
    );
    assert_eq!(
        get(&state, &format!("{}/audit?limit=501", device_path())).status,
        400
    );
    assert_eq!(
        get(&state, &format!("{}/audit?limit=abc", device_path())).status,
        400
    );
}

#[test]
fn bad_ids_and_unknown_events_are_reported() {
    let state = state_with_device();
    assert_eq!(get(&state, "/v1/devices/not-a-uuid/telemetry").status, 400);
    let unknown = Uuid::from_u128(999);
    assert_eq!(
        get(&state, &format!("/v1/audit/{unknown}/explain")).status,
        404
    );
    assert_eq!(
        send(
            &state,
            "POST",
            &format!("/v1/audit/{unknown}/replay"),
            &Value::Null
        )
        .status,
        404
    );
}

#[test]
fn emergency_stop_can_be_engaged_and_released() {
    let state = state_with_device();
    assert_eq!(get(&state, "/v1/emergency-stop").body["engaged"], false);
    assert_eq!(
        send(&state, "POST", "/v1/emergency-stop", &Value::Null).body["engaged"],
        true
    );
    assert_eq!(get(&state, "/v1/emergency-stop").body["engaged"], true);
    assert_eq!(
        send(&state, "DELETE", "/v1/emergency-stop", &Value::Null).body["engaged"],
        false
    );
}

#[test]
fn policies_are_validated_versioned_and_rolled_back() {
    let state = state_with_device();
    let mut v2 = fixtures::policy();
    v2.version = 2;
    v2.max_price_cents = vpp_core::units::CentsPerKwh::new(20.0).unwrap();
    assert_eq!(
        send(
            &state,
            "POST",
            "/v1/policies",
            &serde_json::to_value(&v2).unwrap()
        )
        .status,
        201
    );

    // Re-saving version 2 is a conflict, not an overwrite.
    assert_eq!(
        send(
            &state,
            "POST",
            "/v1/policies",
            &serde_json::to_value(&v2).unwrap()
        )
        .status,
        409
    );

    let mut invalid = v2.clone();
    invalid.version = 3;
    invalid.reserve_floor_percent = vpp_core::units::SocPercent::new(99.0).unwrap();
    assert_eq!(
        send(
            &state,
            "POST",
            "/v1/policies",
            &serde_json::to_value(&invalid).unwrap()
        )
        .status,
        400
    );

    let history = get(&state, "/v1/policies/charge-when-cheap/history");
    assert_eq!(history.body.as_array().unwrap().len(), 2);

    let rolled = send(
        &state,
        "POST",
        "/v1/policies/charge-when-cheap/rollback/1",
        &Value::Null,
    );
    assert_eq!(rolled.status, 201);
    assert_eq!(rolled.body["version"], 3);
    assert_eq!(rolled.body["max_price_cents"], 12.0);
}

#[test]
fn malformed_bodies_are_rejected_not_panicked_on() {
    let state = state_with_device();
    let r = handle(
        &state,
        &request("POST", "/v1/policies", Some(TOKEN), b"{not json"),
    );
    assert_eq!(r.status, 400);
}

#[test]
fn unknown_routes_are_404() {
    let state = state_with_device();
    assert_eq!(get(&state, "/v1/nope").status, 404);
    assert_eq!(get(&state, "/").status, 404);
}

#[test]
fn server_answers_over_a_real_socket() {
    let state = Arc::new(state_with_device());
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let served = Arc::clone(&state);
    std::thread::spawn(move || run_server(&served, server));

    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET /v1/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("\"status\":\"ok\""), "{reply}");

    let mut stream = TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "GET /v1/devices HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");
}

#[test]
fn metrics_are_served_behind_the_token() {
    let state = state_with_device();
    assert_eq!(
        handle(&state, &request("GET", "/v1/metrics", None, &[])).status,
        401
    );
    state
        .orchestrator
        .lock()
        .unwrap()
        .run_cycle(fixtures::now());
    let m = get(&state, "/v1/metrics");
    assert_eq!(m.status, 200);
    assert_eq!(m.body["cycles"], 1);
    assert_eq!(m.body["dispatched"], 1);
}

#[test]
fn static_files_stay_inside_the_ui_directory() {
    let dir = std::env::temp_dir().join(format!("tpt-vpp-ui-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
    std::fs::write(dir.join("assets/app.js"), "1").unwrap();
    let outside = dir.with_extension("secret");
    std::fs::write(&outside, "secret").unwrap();

    let (body, kind) = crate::static_file(&dir, "/").expect("index served");
    assert_eq!(body, b"<html></html>");
    assert!(kind.starts_with("text/html"));
    assert!(crate::static_file(&dir, "/assets/app.js").is_some());
    assert!(crate::static_file(&dir, "/../tpt-vpp-ui-test.secret").is_none());
    assert!(crate::static_file(&dir, "/assets/../../secret").is_none());
    assert!(crate::static_file(&dir, "/%2e%2e/secret").is_none());
    assert!(crate::static_file(&dir, "/missing.js").is_none());
    assert!(crate::static_file(&dir, "//etc").is_none());

    let _ = std::fs::remove_file(&outside);
    let _ = std::fs::remove_dir_all(&dir);
}
