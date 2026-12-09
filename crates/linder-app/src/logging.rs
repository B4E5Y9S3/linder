// SPDX-License-Identifier: GPL-3.0-or-later
//! Logging setup (`tracing`): stderr plus rolling files in the XDG state directory.
//!
//! Control: the `LINDER_LOG` environment variable (standard `tracing` filter syntax) and
//! the `--debug` flag. File paths and names are logged only at `debug`/`trace`.

use linder_core::paths;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Number of daily log files kept.
const MAX_LOG_FILES: usize = 7;

/// Keeps the background log writer alive. Drop it only at process exit.
pub struct LogGuard {
    _file_writer: Option<WorkerGuard>,
}

/// Installs the global subscriber and a panic hook that logs panics.
pub fn init(verbose: bool) -> LogGuard {
    let default_filter = if verbose {
        "warn,linder=debug,linder_core=debug"
    } else {
        "warn,linder=info,linder_core=info"
    };
    let filter =
        EnvFilter::try_from_env("LINDER_LOG").unwrap_or_else(|_| EnvFilter::new(default_filter));

    let logs_dir = paths::logs_dir();
    let (file_layer, guard, file_error) = match open_log_file(&logs_dir) {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            let layer = tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer);
            (Some(layer), Some(guard), None)
        }
        Err(e) => (None, None, Some(e)),
    };

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .with(file_layer)
        .init();

    if let Some(e) = file_error {
        tracing::warn!(error = %e, "could not open the log file; logging to stderr only");
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        verbose,
        "starting Linder"
    );
    tracing::debug!(logs_dir = ?logs_dir, "log directory");

    install_panic_hook();
    LogGuard {
        _file_writer: guard,
    }
}

fn open_log_file(dir: &std::path::Path) -> Result<RollingFileAppender, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("linder")
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(dir)
        .map_err(|e| e.to_string())
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(panic = %info, "the application panicked");
        previous(info);
    }));
}
