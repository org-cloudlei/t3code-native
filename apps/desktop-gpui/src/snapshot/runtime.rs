//! The executor SnapShots' D-Bus sessions, helper processes and deadlines run on: one thread
//! that sleeps in the reactor until something happens, so nothing ticks while idle.

use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

fn executor() -> &'static async_executor::Executor<'static> {
    static EXECUTOR: OnceLock<&'static async_executor::Executor<'static>> = OnceLock::new();
    EXECUTOR.get_or_init(|| {
        let executor: &'static async_executor::Executor<'static> =
            Box::leak(Box::new(async_executor::Executor::new()));
        let _ = std::thread::Builder::new()
            .name("snapshot".into())
            .spawn(|| async_io::block_on(executor.run(std::future::pending::<()>())));
        executor
    })
}

pub fn spawn<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
) -> async_executor::Task<T> {
    executor().spawn(future)
}

pub fn detach(future: impl Future<Output = ()> + Send + 'static) {
    spawn(future).detach();
}

pub async fn sleep(duration: Duration) {
    async_io::Timer::after(duration).await;
}

/// `None` once `duration` passes first.
pub async fn timeout<T>(duration: Duration, future: impl Future<Output = T>) -> Option<T> {
    futures_lite::future::or(async { Some(future.await) }, async {
        sleep(duration).await;
        None
    })
    .await
}

/// Runs blocking work (file and process I/O, accessibility calls) off the executor thread.
pub async fn unblock<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    blocking::unblock(work).await
}

/// A one-shot completion several waiters can await (`Promise.withResolvers`).
#[derive(Clone)]
pub struct Latch<T: Clone> {
    value: std::sync::Arc<std::sync::Mutex<Option<T>>>,
    event: std::sync::Arc<event_listener::Event>,
}

impl<T: Clone> Default for Latch<T> {
    fn default() -> Self {
        Self {
            value: Default::default(),
            event: Default::default(),
        }
    }
}

impl<T: Clone> Latch<T> {
    /// Keeps the first value; later ones are ignored.
    pub fn set(&self, value: T) {
        if let Ok(mut slot) = self.value.lock()
            && slot.is_none()
        {
            *slot = Some(value);
            self.event.notify(usize::MAX);
        }
    }

    pub fn same(&self, other: &Latch<T>) -> bool {
        std::sync::Arc::ptr_eq(&self.value, &other.value)
    }

    pub fn get(&self) -> Option<T> {
        self.value.lock().ok().and_then(|slot| slot.clone())
    }

    pub async fn wait(&self) -> T {
        loop {
            if let Some(value) = self.get() {
                return value;
            }
            let listener = self.event.listen();
            if let Some(value) = self.get() {
                return value;
            }
            listener.await;
        }
    }
}

/// Runs a future to completion on the calling thread.
#[cfg(test)]
pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    async_io::block_on(future)
}
