use anyhow::Result;
use biorouter::logging::{LogFile, LIBRARY_DIRECTIVES};
use tracing_subscriber::{
    filter::LevelFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer,
    Registry,
};

/// Sets up the logging infrastructure for the application.
/// This includes:
/// - A text log file in `logs/server/` (DEBUG level; see [`biorouter::logging`])
/// - The same lines on the error output, which the desktop app keeps in its own log
pub fn setup_logging(name: Option<&str>) -> Result<()> {
    let log_file = LogFile::create("server", name)?;

    let file_layer = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_writer(log_file.clone())
        .with_ansi(false)
        .with_file(true);

    let base_env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        let filter = EnvFilter::new("")
            .add_directive("mcp_client=info".parse().unwrap())
            .add_directive("biorouter=debug".parse().unwrap())
            // The daemon's modules now share the library target prefix. Keep
            // the former library-only modules at info and the rest at debug.
            .add_directive("biorouter_server::auth=info".parse().unwrap())
            .add_directive("biorouter_server::crew=info".parse().unwrap())
            .add_directive("biorouter_server::daemon_service=info".parse().unwrap())
            .add_directive("biorouter_server::launch=info".parse().unwrap())
            .add_directive("biorouter_server::native_client=info".parse().unwrap())
            .add_directive("tower_http=info".parse().unwrap())
            .add_directive(LevelFilter::WARN.into());
        LIBRARY_DIRECTIVES.iter().fold(filter, |filter, directive| {
            filter.add_directive(directive.parse().unwrap())
        })
    });

    let console_layer = fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(true)
        .with_level(true)
        .with_file(true)
        .with_ansi(false)
        .with_line_number(true)
        .pretty();

    let layers = vec![
        file_layer.with_filter(base_env_filter.clone()).boxed(),
        console_layer.with_filter(base_env_filter).boxed(),
    ];

    let subscriber = Registry::default().with(layers);

    subscriber.try_init()?;
    log_file.log_problems();

    Ok(())
}
