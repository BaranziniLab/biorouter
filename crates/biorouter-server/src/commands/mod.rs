use biorouter::config::paths::Paths;
use biorouter_mcp::{
    mcp_server_runner::{serve, McpCommand},
    AutoVisualiserRouter, ComputerControllerServer, DeveloperServer, MemoryServer,
};

mod agent;

pub use agent::run as run_agent;

pub async fn run_mcp(server: McpCommand) -> anyhow::Result<()> {
    // A child of the daemon: it resolves, and never moves.
    crate::logging::setup_logging(Some(&format!("mcp-{}", server.name())))?;
    // The developer server's sandbox and shell settings live in config.yaml too.
    biorouter::config::install_sandbox_settings();
    match server {
        McpCommand::AutoVisualiser => serve(AutoVisualiserRouter::new()).await?,
        McpCommand::ComputerController => serve(ComputerControllerServer::new()).await?,
        McpCommand::WebDocuments => serve(biorouter_mcp::WebDocumentsServer::new()).await?,
        McpCommand::Memory => serve(MemoryServer::new()).await?,
        McpCommand::Developer => {
            let bash_env = Paths::config_dir().join(".bash_env");
            serve(
                DeveloperServer::new()
                    .extend_path_with_shell(true)
                    .bash_env_file(Some(bash_env)),
            )
            .await?
        }
    }

    Ok(())
}
