//! The thread V8 is initialised on, and the only place a thread that runs V8 is started from.
//!
//! V8's default platform write-protects its JIT pages with an x86 memory protection key, and the
//! `PKRU` register that grants access to that key is per-thread and inherited only at clone time.
//! So every thread that touches V8 must descend from the one that called `v8::Initialize` (rusty_v8
//! `new_default_platform` docs). Any other thread faults with `SIGSEGV / SEGV_PKUERR` on its first
//! V8 call and takes the app with it: issue #133, back when BotGuard was the only V8 user and
//! simply spawned its thread again after an idle teardown.
//!
//! BotGuard and the cipher each keep a V8 thread of their own (isolates on one thread must be
//! dropped in reverse creation order, so two independently-lived ones cannot share it), and both
//! are started here, as children of the thread that initialised V8.

use std::sync::{mpsc, OnceLock};
use std::thread;

type Job = (String, Box<dyn FnOnce() + Send>);

/// Run `f` on a new thread named `name`, free to use V8. If no thread can be started, `f` is
/// dropped unrun, so whatever it owns (the receiving end of a command channel) tells the caller.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    static ROOT: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let root = ROOT.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let _ = thread::Builder::new().name("v8-root".into()).spawn(move || {
            // The platform and flags `JsRuntime::try_new` would pick on its own first call.
            deno_core::JsRuntime::init_platform(None, false);
            for (name, f) in rx {
                let _ = thread::Builder::new().name(name).spawn(f);
            }
        });
        tx
    });
    let _ = root.send((name.to_owned(), Box::new(f)));
}

#[cfg(test)]
mod tests {
    /// Two V8 threads, each with an isolate, alive at once. This CPU may have no PKU (then any
    /// thread would do), so this proves the plumbing, not the protection-key rule itself.
    #[test]
    fn two_threads_run_v8_side_by_side() {
        let (tx, rx) = std::sync::mpsc::channel();
        for name in ["v8-test-a", "v8-test-b"] {
            let tx = tx.clone();
            super::spawn(name, move || {
                let mut rt = deno_core::JsRuntime::new(Default::default());
                let ok = rt.execute_script("<test>", "6*7").is_ok();
                let _ = tx.send((std::thread::current().name().map(str::to_owned), ok));
            });
        }
        drop(tx);
        let mut got: Vec<_> = rx.iter().collect();
        got.sort();
        assert_eq!(
            got,
            [(Some("v8-test-a".to_owned()), true), (Some("v8-test-b".to_owned()), true)]
        );
    }
}
