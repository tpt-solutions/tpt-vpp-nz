// SPDX-License-Identifier: MIT OR Apache-2.0
//! Checks that the Rust types and the JSON Schema files in `schemas/` agree.
//! A field added to a type without a matching schema property fails here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::audit::AuditEvent;
use crate::command::{Command, CommandResult, CommandStatus};
use crate::decision::Action;
use crate::fixtures;
use crate::units::Kw;

fn schema(text: &str) -> Value {
    serde_json::from_str(text).expect("schema file is valid JSON")
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().expect("object").keys().cloned().collect()
}

/// Asserts: every required key is present, and every present key is declared.
fn assert_matches(schema_text: &str, instance: &Value) {
    let s = schema(schema_text);
    let required: BTreeSet<String> = s["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let declared: BTreeSet<String> = keys(&s["properties"]);
    let actual = keys(instance);
    assert_eq!(
        required, actual,
        "required fields must equal serialised fields"
    );
    assert!(
        actual.is_subset(&declared),
        "undeclared fields: {:?}",
        actual.difference(&declared).collect::<Vec<_>>()
    );
}

const DEVICE_STATE: &str = include_str!("../../../schemas/device_state.schema.json");
const RATE: &str = include_str!("../../../schemas/fully_loaded_rate.schema.json");
const COMMAND: &str = include_str!("../../../schemas/command.schema.json");
const COMMAND_RESULT: &str = include_str!("../../../schemas/command_result.schema.json");
const AUDIT: &str = include_str!("../../../schemas/audit_event.schema.json");
const COMMON: &str = include_str!("../../../schemas/common.schema.json");

#[test]
fn device_state_matches_schema() {
    let v = serde_json::to_value(fixtures::battery()).unwrap();
    assert_matches(DEVICE_STATE, &v);
}

#[test]
fn rate_matches_schema() {
    let v = serde_json::to_value(fixtures::rate(4.0)).unwrap();
    assert_matches(RATE, &v);
}

#[test]
fn command_matches_schema() {
    let cmd = Command {
        schema_version: crate::SCHEMA_VERSION.to_owned(),
        command_id: fixtures::device_id(),
        device_id: fixtures::device_id(),
        issued_at: fixtures::now(),
        action: Action::SetChargeRate {
            kw: Kw::new(2.5).unwrap(),
        },
    };
    assert_matches(COMMAND, &serde_json::to_value(cmd).unwrap());
}

#[test]
fn command_result_matches_schema() {
    let res = CommandResult {
        schema_version: crate::SCHEMA_VERSION.to_owned(),
        command_id: fixtures::device_id(),
        status: CommandStatus::Executed,
        message: None,
        completed_at: Some(fixtures::now()),
    };
    assert_matches(COMMAND_RESULT, &serde_json::to_value(res).unwrap());
}

#[test]
fn audit_event_matches_schema() {
    let event = AuditEvent {
        schema_version: crate::SCHEMA_VERSION.to_owned(),
        event_id: fixtures::device_id(),
        ts: fixtures::now(),
        device_id: fixtures::device_id(),
        rate_snapshot: Some(fixtures::rate(4.0)),
        policy_id: "charge-when-cheap".to_owned(),
        preconditions_proven: vec!["rate_fresh".to_owned()],
        action_taken: Action::NoAction,
        reasons: vec!["example".to_owned()],
    };
    assert_matches(AUDIT, &serde_json::to_value(event).unwrap());
}

#[test]
fn schema_files_declare_the_current_version() {
    for text in [DEVICE_STATE, RATE, COMMAND, COMMAND_RESULT, AUDIT, COMMON] {
        let s = schema(text);
        assert!(
            s["$id"].as_str().unwrap().ends_with("/1.0.0")
                || s["$id"].as_str().unwrap().ends_with("common/1.0.0")
        );
    }
    assert_eq!(crate::SCHEMA_VERSION, "1.0.0");
}

#[test]
fn minor_bump_documents_are_accepted_and_unknown_fields_ignored() {
    let mut v = serde_json::to_value(fixtures::battery()).unwrap();
    v["schema_version"] = json!("1.4.0");
    v["future_optional_field"] = json!(true);
    let parsed: crate::device::DeviceState = serde_json::from_value(v).unwrap();
    assert!(parsed.validate().is_ok());
}

#[test]
fn major_bump_is_rejected() {
    let mut v = serde_json::to_value(fixtures::battery()).unwrap();
    v["schema_version"] = json!("2.0.0");
    let parsed: crate::device::DeviceState = serde_json::from_value(v).unwrap();
    assert!(parsed.validate().is_err());
}
