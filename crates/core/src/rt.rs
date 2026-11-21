//! The tokio runtime the engine spawns on: one per process, built on first use. The Tauri app hands
//! it to `tauri::async_runtime::set`, so its commands and the engine share it, as they did when
//! everything spawned through Tauri.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

pub fn handle() -> &'static Handle {
    static RT: OnceLock<Runtime> = OnceLock::new();
    // What Tauri builds when nobody sets one: `Runtime::new()`, multi-threaded, IO and timers on.
    RT.get_or_init(|| Runtime::new().expect("could not start the tokio runtime")).handle()
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    handle().spawn(future)
}

pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    handle().spawn_blocking(f)
}

pub fn block_on<F: Future>(future: F) -> F::Output {
    handle().block_on(future)
}
