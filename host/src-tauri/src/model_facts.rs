//! What is known of the model a conversation uses: from the provider worker's
//! catalog, or from a server that says it. Asking needs no credential.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::chat_runtime::ChatHost;
use crate::config::{ConnectorKind, LlmProfileRuntime};
use crate::llm_client::{ImageInput, ModelFacts};

/// A server can load a model with another size, or with images.
const KEEP: Duration = Duration::from_secs(300);
/// A server that said nothing may do so next time.
const KEEP_UNKNOWN: Duration = Duration::from_secs(30);

type Key = (ConnectorKind, String, String);

/// Models asked about before, by kind, address and name.
#[derive(Default)]
pub(crate) struct KnownModels(Mutex<HashMap<Key, (Instant, ModelFacts)>>);

impl KnownModels {
    fn get(&self, key: &Key) -> Option<ModelFacts> {
        let known = self.0.lock().ok()?;
        let (asked, facts) = known.get(key)?;
        let keep = if *facts == ModelFacts::default() {
            KEEP_UNKNOWN
        } else {
            KEEP
        };
        let from_catalog = !matches!(
            key.0,
            ConnectorKind::Ollama | ConnectorKind::OpenAiCompatible
        );
        (from_catalog || asked.elapsed() < keep).then_some(*facts)
    }
}

/// The model this thread uses next.
pub(crate) async fn thread_model(
    host: &Arc<ChatHost>,
    thread_id: &str,
) -> Result<(Option<LlmProfileRuntime>, String), String> {
    let (receipt, identity_id) = {
        let thread = host.store()?.get_thread(thread_id)?;
        (thread.model_profile_receipt, thread.identity_id)
    };
    let Some(id) = identity_id else {
        let (profile, model, _) =
            crate::chat_threads::thread_model_selection(host, receipt).await?;
        return Ok((profile, model));
    };
    let identity = crate::identities::get(&host.identities, &id)?;
    let profile = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .llm_profile(&identity.spec.profile_id)?;
    let model = profile.default_model.clone();
    Ok((Some(profile), model))
}

pub(crate) async fn of_model(
    host: &Arc<ChatHost>,
    profile: &LlmProfileRuntime,
    model: &str,
) -> Result<ModelFacts, String> {
    let key = (profile.kind, profile.base_url.clone(), model.to_owned());
    if let Some(facts) = host.known_models.get(&key) {
        return Ok(facts);
    }
    let (kind, base_url, described) = key.clone();
    let facts = tauri::async_runtime::spawn_blocking(move || {
        crate::llm_client::describe_model(kind, base_url, &described).unwrap_or_default()
    })
    .await
    .map_err(|error| error.to_string())?;
    if let Ok(mut known) = host.known_models.0.lock() {
        known.insert(key, (Instant::now(), facts));
    }
    Ok(facts)
}

/// Whether the model a thread uses next accepts images.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatImageInput {
    pub(crate) model: String,
    pub(crate) image_input: ImageInput,
}

pub(crate) async fn image_input(
    host: &Arc<ChatHost>,
    thread_id: String,
) -> Result<ChatImageInput, String> {
    let (profile, model) = thread_model(host, &thread_id).await?;
    let image_input = match profile {
        Some(profile) => of_model(host, &profile, &model).await?.image_input,
        None => ImageInput::Unknown,
    };
    Ok(ChatImageInput { model, image_input })
}
