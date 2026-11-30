//! In-memory ring buffer of recent log lines (for `/system/logs`) as a tracing layer.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

const CAPACITY: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub at: String,
    pub level: String,
    pub target: String,
    pub message: String,
    #[serde(skip)]
    pub level_num: u8,
}

#[derive(Clone, Default)]
pub struct LogBuffer {
    inner: Arc<Mutex<VecDeque<LogLine>>>,
}

fn level_num(l: &Level) -> u8 {
    match *l {
        Level::ERROR => 5,
        Level::WARN => 4,
        Level::INFO => 3,
        Level::DEBUG => 2,
        Level::TRACE => 1,
    }
}

pub fn parse_level(s: &str) -> u8 {
    match s.to_lowercase().as_str() {
        "error" => 5,
        "warn" | "warning" => 4,
        "debug" => 2,
        "trace" => 1,
        _ => 3,
    }
}

impl LogBuffer {
    pub fn push(&self, line: LogLine) {
        let mut g = self.inner.lock().unwrap();
        if g.len() >= CAPACITY {
            g.pop_front();
        }
        g.push_back(line);
    }

    /// Most recent lines at or above `min_level`, oldest first.
    pub fn recent(&self, min_level: u8, limit: usize) -> Vec<LogLine> {
        let g = self.inner.lock().unwrap();
        let mut v: Vec<LogLine> = g
            .iter()
            .rev()
            .filter(|l| l.level_num >= min_level)
            .take(limit)
            .cloned()
            .collect();
        v.reverse();
        v
    }
}

struct MsgVisitor(String);

impl Visit for MsgVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0.insert_str(0, &format!("{value:?}"));
        } else {
            let _ = write!(self.0, " {}={:?}", field.name(), value);
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0.insert_str(0, value);
        } else {
            let _ = write!(self.0, " {}={}", field.name(), value);
        }
    }
}

impl<S: Subscriber> Layer<S> for LogBuffer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        // Skip very chatty dependency debug/trace output.
        if level_num(meta.level()) < 3 && !meta.target().starts_with("mecofax") {
            return;
        }
        let mut v = MsgVisitor(String::new());
        event.record(&mut v);
        self.push(LogLine {
            at: crate::util::now_str(),
            level: meta.level().to_string().to_lowercase(),
            target: meta.target().to_string(),
            message: v.0.trim().to_string(),
            level_num: level_num(meta.level()),
        });
    }
}
