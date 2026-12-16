// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `tpt-vpp` binary: runs the five-minute cycle and the local API together.
//!
//! Usage:
//!   `tpt-vpp init [--config FILE]`   write a starter config with a new API token
//!   `tpt-vpp [--config FILE] [--simulate]`   run the cycle and the API
//! Configuration comes from the file and `TPT_VPP_*` variables (see `vpp-core::config`).
//! `--simulate` registers a simulated battery so the API and cycle can be exercised
//! without hardware. Prices still come from outside (Phase 2), so the device holds
//! until a price is recorded.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use uuid::Uuid;
use vpp_adapter::sim::SimBattery;
use vpp_api::ApiState;
use vpp_core::config::{Backend, Config};
use vpp_core::device::{DeviceState, Vendor};
use vpp_core::policy::{Policy, PolicyKind};
use vpp_core::units::{CentsPerKwh, Icp, Kw, Kwh, SocPercent};
use vpp_orchestrator::{cycle_start, CycleConfig, Orchestrator};
use vpp_store::postgres::PostgresStore;
use vpp_store::sqlite::SqliteStore;
use vpp_store::{Store, StoreError};

type DynStore = Box<dyn Store>;
type Shared = Arc<Mutex<Orchestrator<DynStore>>>;

fn main() {
    if let Err(e) = run() {
        eprintln!("tpt-vpp: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    vpp_core::logging::init()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("init") {
        let path = args
            .windows(2)
            .find(|w| w[0] == "--config")
            .map_or_else(|| PathBuf::from("tpt-vpp.toml"), |w| PathBuf::from(&w[1]));
        vpp_api::setup::write_initial_config(&path)?;
        println!(
            "wrote {} with a new API token; keep it private",
            path.display()
        );
        return Ok(());
    }
    let simulate = args.iter().any(|a| a == "--simulate");
    let config_path = args
        .windows(2)
        .find(|w| w[0] == "--config")
        .map(|w| PathBuf::from(&w[1]));

    let config = Config::load(config_path.as_deref(), |k| std::env::var(k).ok())?;
    let token = config
        .api
        .token
        .as_ref()
        .map(|t| t.expose().clone())
        .ok_or("api.token or TPT_VPP_API_TOKEN must be set; the API has no anonymous mode")?;

    let store = open_store(&config)?;
    let cycle = CycleConfig {
        max_rate_age_secs: config.prices.max_rate_age_secs,
        ..CycleConfig::default()
    };
    let mut orchestrator: Orchestrator<DynStore> = Orchestrator::new(store, cycle);
    if simulate {
        register_simulated_battery(&mut orchestrator)?;
    }
    let shared: Shared = Arc::new(Mutex::new(orchestrator));
    let mut state = ApiState::new(Arc::clone(&shared), token)?;
    if let Some(dir) = config.api.ui_dir.clone() {
        tracing::info!(dir = %dir.display(), "serving UI");
        state = state.with_ui_dir(dir);
    }

    let cycles = Arc::clone(&shared);
    thread::spawn(move || cycle_loop(cycles));

    let server = tiny_http::Server::http(&config.api.listen)
        .map_err(|e| format!("cannot listen on {}: {e}", config.api.listen))?;
    tracing::info!(listen = %config.api.listen, "API listening");
    vpp_api::run_server(&state, server);
    Ok(())
}

/// Opens the configured backend. The choice is made at run time and used through `Box<dyn Store>`.
fn open_store(config: &Config) -> Result<DynStore, Box<dyn std::error::Error>> {
    Ok(match config.database.backend {
        Backend::Sqlite => Box::new(SqliteStore::open(&config.database.sqlite_path)?),
        Backend::Postgres => {
            let url = config
                .database
                .postgres_url
                .as_ref()
                .ok_or("database.postgres_url or TPT_VPP_POSTGRES_URL must be set for the postgres backend")?;
            Box::new(PostgresStore::connect(url.expose())?)
        }
    })
}

/// Runs a cycle at the start of every five-minute interval, forever.
fn cycle_loop(shared: Shared) {
    loop {
        let now = Utc::now();
        let next = cycle_start(now) + chrono::Duration::minutes(5);
        let wait = (next - now).to_std().unwrap_or(Duration::from_secs(1));
        thread::sleep(wait + Duration::from_millis(50));

        let now = Utc::now();
        let Ok(mut orchestrator) = shared.lock() else {
            tracing::error!("orchestrator lock poisoned; cycle loop stopped");
            return;
        };
        let report = orchestrator.run_cycle(now);
        tracing::info!(
            cycle_start = %report.cycle_start,
            devices = report.devices.len(),
            emergency_stop = report.emergency_stop,
            "cycle complete"
        );
    }
}

fn register_simulated_battery(
    orchestrator: &mut Orchestrator<DynStore>,
) -> Result<(), Box<dyn std::error::Error>> {
    let now = Utc::now();
    let policy = Policy {
        policy_id: "charge-when-cheap".to_owned(),
        kind: PolicyKind::ChargeWhenCheap,
        version: 1,
        max_price_cents: CentsPerKwh::new(12.0)?,
        target_soc_percent: SocPercent::new(80.0)?,
        reserve_floor_percent: SocPercent::new(20.0)?,
    };
    // A restart finds the policy already saved at version 1; that is not an error.
    match orchestrator.store().save_policy(&policy) {
        Ok(()) | Err(StoreError::Conflict(_)) => {}
        Err(e) => return Err(e.into()),
    }
    let device = DeviceState {
        schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
        // Stable across restarts, so the audit trail stays attached to one device.
        device_id: Uuid::new_v5(&Uuid::NAMESPACE_OID, b"tpt-vpp simulated battery"),
        vendor: Vendor::HomeBattery,
        soc_percent: SocPercent::new(40.0)?,
        max_capacity_kwh: Kwh::new(13.5)?,
        current_charge_kw: Kw::new(0.0)?,
        max_charge_kw: Kw::new(5.0)?,
        max_discharge_kw: Kw::new(5.0)?,
        is_plugged_in: true,
        grid_connected: true,
        controllable: true,
        observed_at: now,
    };
    let icp = Icp::new("0000123456NNPA1")?;
    orchestrator.register(Box::new(SimBattery::new(device)), policy, Some(icp), now)?;
    Ok(())
}
