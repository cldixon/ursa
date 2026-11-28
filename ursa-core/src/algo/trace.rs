//! Diagnostic lines a kernel says about its own run (per-level statistics,
//! phase times), for a host that asks for them: the SQL engine passes them
//! on as notices under `SET ursa.notices = 'all'`.
//!
//! The sink is set for the calling thread only, around one call
//! ([`traced`]). A kernel says its lines from the thread it was called on,
//! never from a worker, so a line goes to the sink of the call that made it.
//! Without a sink, [`enabled`] is false and a kernel skips the bookkeeping:
//! results never depend on whether a sink is set.

use std::cell::RefCell;

/// Where a traced call's lines go.
pub type TraceSink = Box<dyn Fn(&str)>;

thread_local! {
    static SINK: RefCell<Option<TraceSink>> = const { RefCell::new(None) };
}

/// Run `f` with `sink` receiving the lines the kernels it calls say on this
/// thread; the sink before is restored after, even on a panic.
pub fn traced<R>(sink: TraceSink, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<TraceSink>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            SINK.with(|s| *s.borrow_mut() = before);
        }
    }
    let before = SINK.with(|s| s.borrow_mut().replace(sink));
    let _restore = Restore(before);
    f()
}

/// Whether this thread has a sink: a kernel gathers what it would say only
/// then.
pub(crate) fn enabled() -> bool {
    SINK.with(|s| s.borrow().is_some())
}

/// Say `line` to this thread's sink, if it has one.
pub(crate) fn say(line: impl FnOnce() -> String) {
    SINK.with(|s| {
        if let Some(sink) = s.borrow().as_ref() {
            sink(&line());
        }
    });
}

/// Elapsed time for a traced line. `std::time::Instant` panics in the
/// browser (wasm32), where every reading is zero instead.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stopwatch {
    #[cfg(not(target_arch = "wasm32"))]
    start: std::time::Instant,
}

impl Stopwatch {
    pub(crate) fn start() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            start: std::time::Instant::now(),
        }
    }

    /// Seconds since [`Stopwatch::start`].
    pub(crate) fn secs(&self) -> f64 {
        #[cfg(not(target_arch = "wasm32"))]
        return self.start.elapsed().as_secs_f64();
        #[cfg(target_arch = "wasm32")]
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn lines_go_to_the_sink_of_the_call() {
        assert!(!enabled());
        say(|| unreachable!("no sink, no line"));
        let said = Rc::new(RefCell::new(Vec::new()));
        let kept = Rc::clone(&said);
        let n = traced(
            Box::new(move |l| kept.borrow_mut().push(l.to_string())),
            || {
                assert!(enabled());
                say(|| "one".into());
                3
            },
        );
        assert_eq!(n, 3);
        assert_eq!(*said.borrow(), ["one"]);
        assert!(!enabled());
    }
}
