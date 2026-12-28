//! A `tracing` layer that reports `error!` events as PostHog exceptions,
//! replacing `sentry-tracing`. Only the message is read: other fields
//! (often `path = %p.display()`) are ignored outright, and the message is
//! scrubbed by [`super::exception::scrub_text`]. Warn and below stay in the
//! local log file.
//!
//! Each source line reports at most [`PER_LINE`] times per process, so an
//! error inside a loop can't flood the pipeline. Keyed by line rather than
//! `tracing` callsite: records from the `log` crate (all of GPUI's) share
//! one callsite per level, so one noisy GPUI line used up the cap for every
//! other (FIL-81).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_log::NormalizeEvent as _;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

use super::{exception, names};

/// Reports per source line per process.
const PER_LINE: u32 = 5;

/// Target, file and line of an error.
type Source = (String, Option<String>, Option<u32>);

#[derive(Default)]
pub struct AnalyticsLayer {
    seen: Mutex<HashMap<Source, u32>>,
}

impl AnalyticsLayer {
    /// Whether this source line may report again (and count it).
    fn admit(&self, meta: &Metadata<'_>) -> bool {
        let source = (
            meta.target().to_string(),
            meta.file().map(str::to_string),
            meta.line(),
        );
        let Ok(mut seen) = self.seen.lock() else {
            return false;
        };
        let count = seen.entry(source).or_default();
        *count += 1;
        *count <= PER_LINE
    }
}

impl<S: Subscriber> Layer<S> for AnalyticsLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        // A `log` record's own target, file and line, not the bridge's.
        let normalized = event.normalized_metadata();
        let meta = normalized.as_ref().unwrap_or_else(|| event.metadata());
        if *meta.level() != Level::ERROR || !super::is_running() {
            return;
        }
        // Never report on ourselves (a failure to send would loop).
        if meta.target().starts_with("filex::diagnostics::analytics") {
            return;
        }
        if !self.admit(meta) {
            return;
        }
        let mut message = MessageOnly::default();
        event.record(&mut message);
        let props = exception::log_error_props(meta.target(), meta.file(), meta.line(), &message.0);
        super::track_raw(names::EXCEPTION, props);
    }
}

/// Collects only the `message` field.
#[derive(Default)]
struct MessageOnly(String);

impl Visit for MessageOnly {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0.push_str(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn message_visitor_ignores_other_fields() {
        // Rendered through a real subscriber so the visitor sees what a
        // live `error!` produces.
        struct Capture(std::sync::Arc<Mutex<Vec<String>>>);
        impl<S: Subscriber> Layer<S> for Capture {
            fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
                let mut m = MessageOnly::default();
                event.record(&mut m);
                self.0.lock().unwrap().push(m.0);
            }
        }
        let out = std::sync::Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(Capture(out.clone()));
        tracing::subscriber::with_default(subscriber, || {
            let path = "/home/bob/secret.txt";
            tracing::error!(path, count = 3, "copy failed");
        });
        assert_eq!(out.lock().unwrap().as_slice(), ["copy failed"]);
    }

    /// Runs `emit` against a layer that records which errors are admitted.
    fn admitted(emit: impl FnOnce()) -> usize {
        #[derive(Default)]
        struct Count(AnalyticsLayer, std::sync::atomic::AtomicUsize);
        struct Shared(std::sync::Arc<Count>);
        impl<S: Subscriber> Layer<S> for Shared {
            fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
                let normalized = event.normalized_metadata();
                if (self.0.0).admit(normalized.as_ref().unwrap_or_else(|| event.metadata())) {
                    self.0.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        let count = std::sync::Arc::new(Count::default());
        let subscriber = tracing_subscriber::registry().with(Shared(count.clone()));
        tracing::subscriber::with_default(subscriber, emit);
        count.1.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    fn a_source_line_is_rate_limited() {
        let once_each = admitted(|| (0..10).for_each(|_| tracing::error!("x")));
        assert_eq!(once_each, PER_LINE as usize);
    }

    /// FIL-81 regression: every `log` record shares one tracing callsite, so
    /// one noisy GPUI line silenced all the others.
    #[test]
    fn a_noisy_log_line_does_not_silence_another() {
        let record = |line| {
            let args = format_args!("invalid window handle");
            tracing_log::format_trace(
                &log::Record::builder()
                    .level(log::Level::Error)
                    .target("gpui_platform_windows")
                    .file(Some("window.rs"))
                    .line(Some(line))
                    .args(args)
                    .build(),
            )
            .unwrap();
        };
        let count = admitted(|| {
            (0..10).for_each(|_| record(1));
            record(2);
        });
        assert_eq!(count, PER_LINE as usize + 1);
    }
}
