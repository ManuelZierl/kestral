//! The surface-to-kernel action path: scope one intent, run it, close its Run.
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::AppId;
use app_host_kernel::kernel::{Kernel, SurfaceActionOutcome};
use app_host_kernel::primitives::grant::DataScope;
use app_host_kernel::primitives::surface::ActionIntent;
use app_host_kernel::services::surfaces::SurfaceBinding;

use crate::config::HostConfigService;
use crate::{agent_account, invocation_executor, llm_provider};

/// Model providers no longer accept unscoped authority. A surface that asks
/// for `llm-provider` work without naming a resource is resolved here to the
/// exact profile (or its egress zone) the provider will use, exactly like Chat
/// and agent model calls, so the kernel checks the grant for that endpoint.
/// An explicit app-supplied scope is left for the kernel and handler to check.
pub(crate) fn surface_intent_with_llm_scope(
    kernel: &Kernel,
    config: &Mutex<HostConfigService>,
    holder: &AppId,
    mut intent: ActionIntent,
) -> Result<ActionIntent, String> {
    if intent.capability.provider != llm_provider::llm_provider_app_id()
        || intent.data_scope != DataScope::None
    {
        return Ok(intent);
    }
    let (profile, zone) = {
        let config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        llm_provider::resolve_target_profile_and_zone(&intent.input, &config)
    };
    intent.data_scope = llm_provider::invocation_data_scope_for_target(
        kernel,
        holder,
        &intent.capability,
        profile.as_deref(),
        zone,
    );
    Ok(intent)
}

pub(crate) async fn submit(
    kernel: Arc<Mutex<Kernel>>,
    config: Arc<Mutex<HostConfigService>>,
    binding: SurfaceBinding,
    intent: ActionIntent,
    progress: app_host_kernel::ProgressReporter,
) -> Result<SurfaceActionOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (run_id, prepared) = {
            let mut kernel = kernel
                .lock()
                .map_err(|_| "kernel lock poisoned".to_string())?;
            let intent = surface_intent_with_llm_scope(&kernel, &config, &binding.app_id, intent)?;
            let timeout = agent_account::surface_action_timeout(&intent.capability.capability);
            kernel
                .prepare_surface_action_with_timeout(&binding, intent, timeout)
                .map_err(|error| error.to_string())?
        };
        progress.report(serde_json::json!({
            "kind": "invocation-start",
            "run_id": run_id.to_string(),
        }));
        let outcome = invocation_executor::execute(
            &kernel,
            &run_id,
            Ok(prepared),
            app_host_kernel::primitives::run::RunTerminalState::Cancelled,
            |token| token.execute_with_progress(progress),
        )
        .map_err(invocation_executor::Failure::message)?;
        Ok(SurfaceActionOutcome {
            run_id,
            result: outcome.result,
        })
    })
    .await
    .map_err(|error| {
        format!("surface action task failed; check the Run before retrying: {error}")
    })?
}
