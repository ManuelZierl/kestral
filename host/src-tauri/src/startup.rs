use std::sync::Mutex;

type StartupAttempt = tokio::sync::watch::Receiver<Option<Result<(), String>>>;

#[derive(Default)]
pub(super) struct Startup(Mutex<Option<StartupAttempt>>);

impl Startup {
    // Each caller holds its own receiver: an immediate retry cannot overwrite
    // a failed attempt before all of its waiters have seen the error.
    pub(super) fn join(
        &self,
        initialize: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
    ) -> Result<StartupAttempt, String> {
        let mut current = self
            .0
            .lock()
            .map_err(|_| "bootstrap lock poisoned".to_string())?;
        if let Some(attempt) = current.as_ref() {
            let reusable = match &*attempt.borrow() {
                Some(result) => result.is_ok(),
                None => attempt.has_changed().is_ok(),
            };
            if reusable {
                return Ok(attempt.clone());
            }
        }
        let (sender, receiver) = tokio::sync::watch::channel(None);
        *current = Some(receiver.clone());
        // A disconnected client must not cancel partially completed startup.
        tauri::async_runtime::spawn(async move {
            sender.send_replace(Some(initialize.await));
        });
        Ok(receiver)
    }

    pub(super) async fn result(mut attempt: StartupAttempt) -> Result<(), String> {
        let result = attempt
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "startup task terminated before reporting readiness".to_string())?;
        result
            .as_ref()
            .expect("waited for a startup result")
            .clone()
    }
}
