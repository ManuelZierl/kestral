//! Per-thread admission. Never acquire the kernel or await while holding
//! the registry lock. A reservation, unlike the lock, can span a send.
use crate::chat_store::{ChatRequestState, ChatStore, ChatThread};
use app_host_kernel::ids::RunId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

struct SendState {
    cancelled: Arc<AtomicBool>,
    run_ids: Vec<RunId>,
    request_id: String,
    message: String,
}

enum Operation {
    Sending(SendState),
    Deleting,
}

#[derive(Default)]
pub(crate) struct ChatOperations(Mutex<HashMap<String, Operation>>);

pub(crate) struct Reservation {
    operations: Arc<ChatOperations>,
    thread_id: String,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(mut active) = self.operations.0.lock() {
            active.remove(&self.thread_id);
        }
    }
}

impl ChatOperations {
    fn lock(&self) -> Result<MutexGuard<'_, HashMap<String, Operation>>, String> {
        self.0
            .lock()
            .map_err(|_| "chat execution lock poisoned".into())
    }

    fn reservation(self: &Arc<Self>, thread_id: &str) -> Reservation {
        Reservation {
            operations: self.clone(),
            thread_id: thread_id.into(),
        }
    }

    /// Outer Ok means a new reservation or a completed, idempotent retry.
    pub fn admit(
        self: &Arc<Self>,
        store: &Mutex<ChatStore>,
        thread_id: &str,
        request_id: &str,
        message: &str,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Admission, String> {
        let mut active = self.lock()?;
        if matches!(active.get(thread_id), Some(Operation::Deleting)) {
            return Err("this chat is being deleted".into());
        }
        let mut store = store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        close_abandoned_request(&active, &mut store, thread_id)?;
        match store.request_state(thread_id, request_id, message)? {
            Some(ChatRequestState::Completed) => {
                return Ok(Admission::Completed(Box::new(store.get_thread(thread_id)?)));
            }
            Some(ChatRequestState::Pending) => {
                if let Some(Operation::Sending(send)) = active.get(thread_id) {
                    if send.request_id == request_id && send.message == message {
                        return Err("this chat request is still running".into());
                    }
                }
                return Err("this chat request was interrupted; it was not replayed because external effects may already have occurred".into());
            }
            None => (),
        }
        if active.contains_key(thread_id) {
            return Err("a message is already running for this chat".into());
        }
        active.insert(
            thread_id.into(),
            Operation::Sending(SendState {
                cancelled,
                run_ids: vec![],
                request_id: request_id.into(),
                message: message.into(),
            }),
        );
        Ok(Admission::Started(self.reservation(thread_id)))
    }

    /// Reads a chat, so that a message whose send was lost is shown as
    /// interrupted right away and not only at the next send.
    pub fn read_thread(
        &self,
        store: &Mutex<ChatStore>,
        thread_id: &str,
    ) -> Result<ChatThread, String> {
        let active = self.lock()?;
        let mut store = store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        close_abandoned_request(&active, &mut store, thread_id)?;
        store.get_thread(thread_id)
    }

    pub fn reserve_delete(self: &Arc<Self>, thread_id: &str) -> Result<Reservation, String> {
        let mut active = self.lock()?;
        match active.get(thread_id) {
            Some(Operation::Sending(_)) => {
                return Err("cancel the running message before deleting this chat".into())
            }
            Some(Operation::Deleting) => return Err("this chat is being deleted".into()),
            None => (),
        }
        active.insert(thread_id.into(), Operation::Deleting);
        Ok(self.reservation(thread_id))
    }

    pub fn track(&self, thread_id: &str, run_id: RunId) {
        if let Ok(mut active) = self.lock() {
            if let Some(Operation::Sending(send)) = active.get_mut(thread_id) {
                send.run_ids.push(run_id);
            }
        }
    }

    pub fn cancel(&self, thread_id: &str) -> Result<Vec<RunId>, String> {
        let active = self.lock()?;
        let Some(Operation::Sending(send)) = active.get(thread_id) else {
            return Err("no message is running for this chat".into());
        };
        send.cancelled.store(true, Ordering::Release);
        Ok(send.run_ids.clone())
    }

    /// Change something the running send of this thread already read.
    pub fn without_send<T>(
        &self,
        thread_id: &str,
        update: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let active = self.lock()?;
        if active.contains_key(thread_id) {
            return Err("cancel or finish the running message before changing this chat".into());
        }
        update()
    }

    /// Caller already holds the kernel lock. Exclude new sends until the
    /// synchronous provider/credential update finishes.
    pub fn without_sends<T>(
        &self,
        update: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let active = self.lock()?;
        if active
            .values()
            .any(|op| matches!(op, Operation::Sending(_)))
        {
            return Err("cancel or finish running Chat messages before changing provider settings or credentials".into());
        }
        update()
    }
}

/// Without a reservation, a pending request lost its send (for example because
/// the client's request was dropped). Close it so the chat can continue.
fn close_abandoned_request(
    active: &HashMap<String, Operation>,
    store: &mut ChatStore,
    thread_id: &str,
) -> Result<(), String> {
    if active.contains_key(thread_id) {
        return Ok(());
    }
    store.interrupt_abandoned_requests(thread_id)
}

pub(crate) enum Admission {
    Started(Reservation),
    Completed(Box<ChatThread>),
}

#[cfg(test)]
mod tests;
