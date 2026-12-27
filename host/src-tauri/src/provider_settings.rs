//! Changes to model provider profiles, credentials and the default provider.
//!
//! Admission of a Chat send and each change here share the send registry lock.
//! A new send either observes the completed change or prevents it altogether.
use std::sync::Arc;

use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::grant::DataScope;
use app_host_kernel::JsonObject;

use crate::chat_runtime::ChatHost;
use crate::chrome::{OAuthPublicEvent, PendingOAuthSessions};
use crate::config::{ConnectorConfigView, HostConfig, HostConfigService};
use crate::kernel_access::with_kernel_blocking;
use crate::{egress, llm_client, llm_provider};

/// Run one synchronous provider or credential change.
pub(crate) async fn with_provider_change<T: Send + 'static>(
    host: Arc<ChatHost>,
    provider: bool,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let active = host.chat_operations.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        if !provider {
            return operation(kernel);
        }
        active.without_sends(|| operation(kernel))
    })
    .await
}

pub(crate) async fn update_host_config(
    host: &Arc<ChatHost>,
    patch: JsonObject,
) -> Result<HostConfig, String> {
    let config = host.config.clone();
    with_provider_change(host.clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let updated = config.update_host_config(patch)?;
        config.refresh_active_llm_secret(kernel);
        Ok(updated)
    })
    .await
}

pub(crate) async fn upsert_connector(
    host: &Arc<ChatHost>,
    connector: ConnectorConfigView,
    acknowledge_data_egress: bool,
) -> Result<ConnectorConfigView, String> {
    let config = host.config.clone();
    with_provider_change(host.clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        // A previously local profile must never transfer its exact grants to
        // a different endpoint. Require explicit removal and re-authorization.
        if let Some(old) = config.list_connector_configs().iter().find(|c| c.id == connector.id) {
            if (old.kind != connector.kind || old.base_url != connector.base_url)
                && kernel.installed_apps().any(|app| kernel.grants_for(&app.manifest.app_id).iter().any(|grant|
                    grant.scope.provider() == &llm_provider::llm_provider_app_id()
                    && matches!(&grant.data_scope, DataScope::Resources { resource_ids }
                        if resource_ids.contains(&llm_provider::llm_profile_resource_id(&connector.id))))) {
                return Err("Revoke exact profile permissions before changing the provider endpoint.".into());
            }
        }
        let connector = if acknowledge_data_egress {
            config.upsert_connector_config_with_egress_acknowledgement(connector)?
        } else {
            config.upsert_connector_config(connector)?
        };
        config.refresh_active_llm_secret(kernel);
        egress::refresh(kernel, &config);
        Ok(connector)
    })
    .await
}

pub(crate) async fn delete_connector(
    host: &Arc<ChatHost>,
    connector_id: String,
) -> Result<(), String> {
    let config = host.config.clone();
    with_provider_change(host.clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        kernel
            .revoke_grants_for_resource(&llm_provider::llm_profile_resource_id(&connector_id))
            .map_err(|error| error.to_string())?;
        config.delete_connector_config(&connector_id)?;
        HostConfigService::clear_llm_profile_secrets(kernel, &connector_id);
        config.refresh_active_llm_secret(kernel);
        egress::refresh(kernel, &config);
        Ok(())
    })
    .await
}

/// Start an OAuth login on a worker thread and return its session id.
pub(crate) fn start_oauth_login(
    host: Arc<ChatHost>,
    oauth: Arc<PendingOAuthSessions>,
    connector_id: String,
) -> Result<String, String> {
    let (profile, previous) = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let profile = config.llm_profile(&connector_id)?;
        let previous = if profile.kind.defaults().oauth_credential_required {
            config.read_llm_profile_oauth_credential(&connector_id)?
        } else {
            None
        };
        (profile, previous)
    };
    if !profile.kind.defaults().oauth_credential_required {
        return Err(format!(
            "LLM profile '{connector_id}' is not an OAuth profile"
        ));
    }
    if profile
        .oauth_secret_ref
        .as_deref()
        .is_none_or(|name| name.trim().is_empty())
    {
        return Err(format!(
            "LLM profile '{connector_id}' has no OAuth secret reference"
        ));
    }
    // Say so now, not after the whole sign-in at the provider.
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .require_credential_store()?;

    let session_id = uuid::Uuid::new_v4().to_string();
    let (sender, controls) = std::sync::mpsc::channel();
    oauth.register(session_id.clone(), connector_id.clone(), sender)?;
    let task_session_id = session_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = llm_client::run_oauth_login(
            &task_session_id,
            profile.kind,
            profile.base_url.clone(),
            &oauth,
            controls,
        );
        match result {
            Ok(credential) => {
                let persist = (|| {
                    let serialized = credential.serialize()?;
                    let mut kernel = host
                        .kernel
                        .lock()
                        .map_err(|_| "kernel lock poisoned".to_string())?;
                    host.chat_operations.without_sends(|| {
                        let mut config = host
                            .config
                            .lock()
                            .map_err(|_| "config lock poisoned".to_string())?;
                        config.require_current_credential(&profile, previous.as_deref())?;
                        config.write_llm_profile_oauth_credential(
                            &mut kernel,
                            &connector_id,
                            serialized,
                        )
                    })
                })();
                match persist {
                    Ok(()) => {
                        let _ = oauth.publish(OAuthPublicEvent::Completed {
                            session_id: task_session_id.clone(),
                        });
                    }
                    Err(error) => {
                        let _ = oauth.publish(OAuthPublicEvent::Failed {
                            session_id: task_session_id.clone(),
                            message: bounded_public_error(error),
                        });
                    }
                }
            }
            Err(error) => {
                let _ = oauth.publish(if oauth.was_cancelled(&task_session_id) {
                    OAuthPublicEvent::Cancelled {
                        session_id: task_session_id.clone(),
                    }
                } else {
                    OAuthPublicEvent::Failed {
                        session_id: task_session_id.clone(),
                        message: bounded_public_error(error.to_string()),
                    }
                });
            }
        }
        oauth.finish(&task_session_id);
    });
    Ok(session_id)
}

fn bounded_public_error(mut value: String) -> String {
    const MAX_BYTES: usize = 16 * 1024;
    if value.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    value
}
