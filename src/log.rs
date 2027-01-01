use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

impl LogLevel {
    fn as_aqt_label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }
}

pub type LogCallback = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Logger {
    callback: Option<LogCallback>,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Logger {
    pub fn stderr_only() -> Self {
        Self::default()
    }

    pub fn with_callback(callback: LogCallback) -> Self {
        Self {
            callback: Some(callback),
            lines: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn log(&self, level: LogLevel, msg: impl AsRef<str>) {
        // Match aqt's brief formatter: `%(levelname)-8s: %(message)s`
        let formatted = format!("{:<8}: {}", level.as_aqt_label(), msg.as_ref());
        if let Some(cb) = &self.callback {
            cb(&formatted);
        } else {
            eprintln!("{formatted}");
        }
        if let Ok(mut guard) = self.lines.lock() {
            guard.push(formatted);
        }
    }

    pub fn info(&self, msg: impl AsRef<str>) {
        self.log(LogLevel::Info, msg);
    }

    pub fn warn(&self, msg: impl AsRef<str>) {
        self.log(LogLevel::Warning, msg);
    }

    pub fn error(&self, msg: impl AsRef<str>) {
        self.log(LogLevel::Error, msg);
    }
}
