# Writing a device adapter

An adapter connects one kind of device to tpt-vpp. The decision engine never talks to a device
directly: it sees the `DeviceState` the adapter reports and the `Command` the adapter receives.

## The trait

`vpp-adapter` defines `DeviceAdapter`:

- `info()` returns `AdapterInfo` (name, vendor, version).
- `device_id()` returns the stable device identifier.
- `health()` returns `Health`. Report `Unreachable` if the device cannot be reached.
- `poll_state()` returns the current `DeviceState`. Errors are `AdapterError::Unreachable` or
  `AdapterError::Protocol`.
- `set_command(&Command)` applies a command and returns a `CommandResult`. **It must be
  idempotent**: the orchestrator retries on failure, and the same `command_id` must not apply
  twice.

## Rules the engine relies on

- Report what the device says, not what you expect. If a value is unknown, leave it `None`; the
  engine holds rather than guesses.
- Set `controllable = false` when commands cannot be applied. The engine then gives advice only.
- Never return a state that fails `DeviceState::validate`.
- Do not panic on device input. Return an error.

## Test it with the contract suite

`vpp_adapter::contract::run` checks the rules above against any adapter. Add a test that builds
your adapter and calls it:

```rust
#[test]
fn my_adapter_meets_contract() {
    let mut adapter = MyAdapter::new(/* ... */);
    let now = chrono::Utc::now();
    vpp_adapter::contract::run(&mut adapter, now).expect("contract");
}
```

The suite includes a deliberately broken adapter that must fail, so the suite itself is tested.

## Supervision

Adapters that fail repeatedly are restarted with `RestartPolicy` (exponential backoff with
jitter in [0.8, 1.0] of the delay, and a give-up limit). Keep `poll_state` cheap so one slow
device does not hold up the five-minute cycle.

## Not yet available

- One binary per adapter (process isolation). Adapters currently run in-process.
- Config-driven generic adapters (Modbus, MQTT, OCPP). See Phase 6 in todo.md.
