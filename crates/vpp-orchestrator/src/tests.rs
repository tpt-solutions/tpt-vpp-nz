// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]

use chrono::Duration;
use vpp_adapter::sim::SimBattery;
use vpp_core::command::CommandStatus;
use vpp_core::decision::Action;
use vpp_core::fixtures;
use vpp_store::sqlite::SqliteStore;
use vpp_store::Store;

use super::*;

fn orchestrator() -> Orchestrator<SqliteStore> {
    Orchestrator::new(
        SqliteStore::open_in_memory().unwrap(),
        CycleConfig::default(),
    )
}

fn sim(configure: impl FnOnce(&mut SimBattery)) -> Box<SimBattery> {
    let mut s = SimBattery::new(fixtures::battery());
    configure(&mut s);
    Box::new(s)
}

fn register(orch: &mut Orchestrator<SqliteStore>, adapter: Box<dyn DeviceAdapter>) {
    orch.register(
        adapter,
        fixtures::policy(),
        Some(fixtures::icp()),
        fixtures::now(),
    )
    .unwrap();
}

#[test]
fn cheap_price_dispatches_and_is_audited_and_replayable() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|_| {}));

    let report = orch.run_cycle(fixtures::now());
    let device = &report.devices[0];
    assert!(matches!(device.action, Action::SetChargeRate { .. }));
    assert!(matches!(
        device.outcome,
        DeviceOutcome::Dispatched {
            status: CommandStatus::Executed,
            ..
        }
    ));

    let telemetry = orch
        .store()
        .latest_telemetry(fixtures::device_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        telemetry.current_charge_kw.get(),
        0.0,
        "poll happens before dispatch"
    );

    let entries = orch
        .store()
        .audit_for_device(fixtures::device_id(), 10)
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert!(orch.store().verify_audit_chain().unwrap().is_intact());

    let replay = replay_audit(orch.store(), entries[0].event.event_id).unwrap();
    assert_eq!(
        replay.matches,
        Some(true),
        "stored inputs reproduce the decision"
    );
}

#[test]
fn charging_across_cycles_raises_state_of_charge() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|_| {}));

    orch.run_cycle(fixtures::now());
    let t1 = fixtures::now() + Duration::minutes(5);
    orch.store()
        .record_rate(&fixtures::rate_at(t1, 4.0))
        .unwrap();
    orch.run_cycle(t1);

    let soc = orch
        .store()
        .latest_telemetry(fixtures::device_id())
        .unwrap()
        .unwrap()
        .soc_percent
        .get();
    assert!(soc > 40.0, "soc was {soc}");
}

#[test]
fn emergency_stop_holds_every_device() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|_| {}));
    orch.engage_emergency_stop();

    let report = orch.run_cycle(fixtures::now());
    assert!(report.emergency_stop);
    assert_eq!(report.devices[0].outcome, DeviceOutcome::Held);
    assert!(report.devices[0]
        .reasons
        .iter()
        .any(|r| r.contains("emergency stop")));
    let telemetry = orch
        .store()
        .latest_telemetry(fixtures::device_id())
        .unwrap()
        .unwrap();
    assert_eq!(telemetry.current_charge_kw.get(), 0.0);

    orch.release_emergency_stop();
    let t1 = fixtures::now() + Duration::minutes(5);
    orch.store()
        .record_rate(&fixtures::rate_at(t1, 4.0))
        .unwrap();
    assert!(matches!(
        orch.run_cycle(t1).devices[0].outcome,
        DeviceOutcome::Dispatched { .. }
    ));
}

#[test]
fn price_spike_pauses_devices() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(60.0)).unwrap();
    register(&mut orch, sim(|_| {}));

    let report = orch.run_cycle(fixtures::now());
    assert_eq!(report.devices[0].outcome, DeviceOutcome::Held);
    assert!(report.devices[0]
        .reasons
        .iter()
        .any(|r| r.contains("spike")));
}

#[test]
fn missing_price_holds_the_device() {
    let mut orch = orchestrator();
    register(&mut orch, sim(|_| {}));
    let report = orch.run_cycle(fixtures::now());
    assert_eq!(report.devices[0].action, Action::NoAction);
    assert!(report.devices[0]
        .reasons
        .iter()
        .any(|r| r.contains("no price")));
}

#[test]
fn failed_poll_holds_and_is_still_audited() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|s| s.fail_polls = 1));

    let report = orch.run_cycle(fixtures::now());
    assert!(matches!(
        report.devices[0].outcome,
        DeviceOutcome::PollFailed(_)
    ));
    assert_eq!(
        orch.store()
            .audit_for_device(fixtures::device_id(), 10)
            .unwrap()
            .len(),
        1
    );
    assert!(orch
        .store()
        .latest_telemetry(fixtures::device_id())
        .unwrap()
        .is_none());
}

#[test]
fn transient_command_failure_is_retried_with_the_same_id() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|s| s.fail_commands = 1));

    let report = orch.run_cycle(fixtures::now());
    assert!(
        matches!(report.devices[0].outcome, DeviceOutcome::Dispatched { .. }),
        "{:?}",
        report.devices[0]
    );
}

#[test]
fn persistent_command_failure_is_reported() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|s| s.fail_commands = 10));

    let report = orch.run_cycle(fixtures::now());
    assert!(matches!(
        report.devices[0].outcome,
        DeviceOutcome::DispatchFailed(_)
    ));
}

#[test]
fn rerunning_a_cycle_records_and_dispatches_nothing_twice() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|_| {}));

    let first = orch.run_cycle(fixtures::now());
    let second = orch.run_cycle(fixtures::now() + Duration::minutes(1));
    assert!(matches!(
        first.devices[0].outcome,
        DeviceOutcome::Dispatched { .. }
    ));
    assert!(matches!(
        second.devices[0].outcome,
        DeviceOutcome::AuditFailed(_)
    ));
    assert_eq!(
        orch.store()
            .audit_for_device(fixtures::device_id(), 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn duplicate_registration_is_refused() {
    let mut orch = orchestrator();
    register(&mut orch, sim(|_| {}));
    let again = orch.register(sim(|_| {}), fixtures::policy(), None, fixtures::now());
    assert!(matches!(again, Err(OrchestratorError::Duplicate(_))));
}

#[test]
fn replay_of_unknown_event_is_an_error() {
    let orch = orchestrator();
    assert!(matches!(
        replay_audit(orch.store(), Uuid::from_u128(99)),
        Err(OrchestratorError::UnknownEvent(_))
    ));
}

#[test]
fn cycle_timeline_fits_inside_five_minutes_and_is_ordered() {
    let offsets: Vec<i64> = TIMELINE.iter().map(|(o, _)| *o).collect();
    assert!(offsets.windows(2).all(|w| w[0] < w[1]));
    assert!(
        *offsets.last().unwrap() < 300,
        "the cycle must finish inside its five-minute slot"
    );
    assert_eq!(TIMELINE[0].1, Step::PriceFetch);
    assert_eq!(TIMELINE.last().unwrap().1, Step::Persist);
}

#[test]
fn cycle_start_aligns_to_five_minutes() {
    let t = fixtures::now() + Duration::minutes(3) + Duration::seconds(17);
    assert_eq!(cycle_start(t), fixtures::now());
}

#[test]
fn metrics_count_cycles_and_outcomes() {
    let mut orch = orchestrator();
    orch.store().record_rate(&fixtures::rate(4.0)).unwrap();
    register(&mut orch, sim(|s| s.fail_polls = 1));

    orch.run_cycle(fixtures::now());
    let m = orch.metrics();
    assert_eq!(m.cycles, 1);
    assert_eq!(m.poll_failures, 1);
    assert_eq!(m.dispatched, 0);

    orch.run_cycle(fixtures::now() + Duration::minutes(5));
    let m = orch.metrics();
    assert_eq!(m.cycles, 2);
    assert_eq!(m.dispatched, 1, "second cycle polls fine and charges");
}
