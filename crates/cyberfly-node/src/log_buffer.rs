use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::fmt;
use std::sync::Arc;

use chrono::Utc;
use cyberfly_core::{LogEntry, LogLevel};
use once_cell::sync::OnceCell;
use parking_lot::RwLock;
#[cfg(not(target_arch = "wasm32"))]
use tracing::{Event, Subscriber};
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::Layer;
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::layer::{Context, SubscriberExt};
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::util::SubscriberInitExt;
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::{EnvFilter, Registry};

const MAX_LOG_ENTRIES: usize = 500;

static LOG_BUFFER: OnceCell<Arc<RwLock<VecDeque<LogEntry>>>> = OnceCell::new();
#[cfg(not(target_arch = "wasm32"))]
static LOG_INIT: OnceCell<()> = OnceCell::new();

fn log_buffer() -> &'static Arc<RwLock<VecDeque<LogEntry>>> {
    LOG_BUFFER.get_or_init(|| Arc::new(RwLock::new(VecDeque::with_capacity(MAX_LOG_ENTRIES))))
}

pub fn add_log_entry(level: LogLevel, message: String) {
    let buffer = log_buffer();
    let mut guard = buffer.write();
    if guard.len() >= MAX_LOG_ENTRIES {
        guard.pop_front();
    }
    guard.push_back(LogEntry {
        timestamp_ms: Utc::now().timestamp_millis(),
        level,
        message,
    });
}

pub fn get_logs(limit: Option<usize>) -> Vec<LogEntry> {
    let buffer = log_buffer();
    let guard = buffer.read();
    let take = limit.unwrap_or(100);
    let mut items: Vec<LogEntry> = guard.iter().rev().take(take).cloned().collect();
    items.reverse();
    items
}

pub fn clear_logs() {
    log_buffer().write().clear();
}

#[cfg(not(target_arch = "wasm32"))]
struct MessageVisitor {
    message: String,
    fields: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.fields.push(format!("{}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct BufferLayer;

#[cfg(not(target_arch = "wasm32"))]
impl<S: Subscriber> Layer<S> for BufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let target = meta.target();

        // Suppress noisy internal iroh/quinn chatter below WARN level.
        if (target.starts_with("iroh") || target.starts_with("quinn"))
            && *meta.level() > tracing::Level::WARN
        {
            return;
        }

        let mut visitor = MessageVisitor {
            message: String::new(),
            fields: Vec::new(),
        };
        event.record(&mut visitor);

        let level = match *meta.level() {
            tracing::Level::ERROR => LogLevel::Error,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::INFO => LogLevel::Info,
            tracing::Level::DEBUG | tracing::Level::TRACE => LogLevel::Debug,
        };

        let full_msg = if visitor.fields.is_empty() {
            format!("{target}: {}", visitor.message)
        } else if visitor.message.is_empty() {
            format!("{target}: {}", visitor.fields.join(" "))
        } else {
            format!("{target}: {} ({})", visitor.message, visitor.fields.join(" "))
        };
        add_log_entry(level, full_msg);
    }
}

/// Initialize cross-platform tracing subscriber + circular log buffer once.
#[cfg(not(target_arch = "wasm32"))]
pub fn init_logging() {
    LOG_INIT.get_or_init(|| {
        let filter = EnvFilter::try_new(
            "warn,cyberfly_node=info,cyberfly_app=info,cyberfly_core=info,iroh=error,iroh_gossip=error,iroh_relay=error,quinn=error",
        )
        .unwrap_or_else(|_| EnvFilter::new("info"));

        let fmt_layer = tracing_subscriber::fmt::layer().with_target(true);
        let _ = Registry::default()
            .with(filter)
            .with(fmt_layer)
            .with(BufferLayer)
            .try_init();
    });
}

#[cfg(target_arch = "wasm32")]
pub fn init_logging() {
    add_log_entry(LogLevel::Info, "Browser logger initialized".to_owned());
}
