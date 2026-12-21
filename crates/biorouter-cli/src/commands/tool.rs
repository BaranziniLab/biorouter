use std::io::{IsTerminal, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, ensure, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::Request;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::task::AbortOnDropHandle;
use url::{Host, Position, Url};

use super::{needs_terminal, print_line};

const OUTSIDE_SHELL: &str = "biorouter tool works only inside a Biorouter chat's shell.";
const LOCAL_DOOR_REQUIRED: &str = "biorouter tool needs a loopback chat tool URL.";
const DOOR_ENDED: &str =
    "This command's chat tool call ended, so biorouter tool can't reach its tools any more.";

#[derive(Debug, clap::Subcommand)]
pub(crate) enum ToolCommand {
    /// List the tools available in this chat's shell.
    List,
    /// Show a tool's input schema.
    Show { name: String },
    /// Call a tool with a JSON object from an argument, a file, or stdin.
    Call {
        name: String,
        /// Pass the argument object directly.
        #[arg(long, conflicts_with = "args_file")]
        args: Option<String>,
        /// Read the argument object from a file.
        #[arg(long, value_name = "PATH")]
        args_file: Option<PathBuf>,
        /// Print the full JSON-RPC result object.
        #[arg(long)]
        json: bool,
    },
}

struct Door {
    url: Url,
    address: SocketAddr,
}

impl Door {
    fn from_environment() -> Result<Self> {
        let raw = std::env::var_os("BIOROUTER_TOOL_DOOR").filter(|value| !value.is_empty());
        needs_terminal::require(raw.is_some(), OUTSIDE_SHELL)?;
        let url = raw
            .as_deref()
            .and_then(std::ffi::OsStr::to_str)
            .and_then(|raw| Url::parse(raw).ok())
            .and_then(Self::validated);
        needs_terminal::require(url.is_some(), LOCAL_DOOR_REQUIRED)?;
        Ok(url.expect("validated loopback door"))
    }

    fn validated(url: Url) -> Option<Self> {
        let ip = match url.host()? {
            Host::Ipv4(ip) => IpAddr::V4(ip),
            Host::Ipv6(ip) => IpAddr::V6(ip),
            Host::Domain("localhost") => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Host::Domain(_) => return None,
        };
        let nonce = url.path().strip_prefix("/tool_bridge/")?;
        if !ip.is_loopback()
            || url.scheme() != "http"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || nonce.is_empty()
            || nonce.contains('/')
        {
            return None;
        }
        let address = SocketAddr::new(ip, url.port_or_known_default()?);
        Some(Self { url, address })
    }

    fn without_door_url(&self, text: &str) -> String {
        let nonce = self.url.path().trim_start_matches("/tool_bridge/");
        text.replace(self.url.as_str(), "[tool door withheld]")
            .replace(nonce, "[tool door withheld]")
    }

    async fn request(&self, method: &'static str, params: Value) -> Result<Value> {
        const RPC_TIMEOUT: Duration = Duration::from_secs(280);
        // Direct HTTP to a validated address keeps the grant out of proxies,
        // DNS lookups, and redirects. Transport errors may contain the path.
        let response = tokio::time::timeout(RPC_TIMEOUT, self.exchange(method, params))
            .await
            .map_err(|_| anyhow!("The chat tool call timed out."))?
            .map_err(|_| anyhow!("Could not reach the chat tool door."))?;
        ensure!(
            response["jsonrpc"] == "2.0" && response["id"] == 1,
            "Invalid response from the chat tool door."
        );
        if let Some(error) = response.get("error") {
            needs_terminal::require(error["code"].as_i64() != Some(-32001), DOOR_ENDED)?;
            return Err(anyhow!("The chat tool door refused the request."));
        }
        response
            .get("result")
            .cloned()
            .ok_or_else(|| anyhow!("The chat tool door returned no result."))
    }

    async fn exchange(&self, method: &'static str, params: Value) -> Result<Value> {
        let stream = biorouter::net::connect_non_inheritable(self.address).await?;
        let (mut sender, connection) =
            http1::handshake(hyper_util::rt::TokioIo::new(stream)).await?;
        let _connection = AbortOnDropHandle::new(tokio::spawn(connection));
        let request = Request::post(self.url.path())
            .header("Host", &self.url[Position::BeforeHost..Position::AfterPort])
            .header("Content-Type", "application/json")
            .body(Full::new(Bytes::from(
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
            )))?;
        let response = sender.send_request(request).await?;
        ensure!(response.status().is_success(), "Invalid HTTP status.");
        let bytes = response.into_body().collect().await?.to_bytes();
        Ok(serde_json::from_slice(&bytes)?)
    }

    async fn list(&self) -> Result<Vec<ListedTool>> {
        let result = self.request("tools/list", json!({})).await?;
        let listing: ToolList = serde_json::from_value(result)
            .map_err(|_| anyhow!("The chat tool door returned an invalid tool list."))?;
        Ok(listing.tools)
    }
}

#[derive(Deserialize)]
struct ToolList {
    tools: Vec<ListedTool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedTool {
    name: String,
    #[serde(default)]
    description: String,
    input_schema: Value,
}

fn first_sentence(description: &str) -> &str {
    let description = description.trim();
    description
        .char_indices()
        .find_map(|(offset, ch)| {
            if !matches!(ch, '.' | '!' | '?') {
                return None;
            }
            let (sentence, rest) = description.split_at(offset + ch.len_utf8());
            (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(sentence)
        })
        .unwrap_or(description)
}

fn read_arguments(args: Option<String>, args_file: Option<PathBuf>) -> Result<Value> {
    let input = match (args, args_file) {
        (Some(input), _) => input,
        (_, Some(path)) => std::fs::read_to_string(path)
            .map_err(|_| anyhow!("Could not read the tool arguments file."))?,
        (None, None) => {
            let mut input = String::new();
            if !std::io::stdin().is_terminal() {
                std::io::stdin().read_to_string(&mut input)?;
            }
            if input.trim().is_empty() {
                return Ok(json!({}));
            }
            input
        }
    };
    match serde_json::from_str::<Value>(&input) {
        Ok(value @ Value::Object(_)) => Ok(value),
        _ => Err(anyhow!("Tool arguments must be a JSON object.")),
    }
}

fn text_blocks(result: &Value) -> impl Iterator<Item = &str> {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
}

pub(crate) async fn handle(command: ToolCommand) -> Result<()> {
    let door = Door::from_environment()?;
    match command {
        ToolCommand::List => {
            for tool in door.list().await? {
                let entry = format!("{}  {}", tool.name, first_sentence(&tool.description));
                print_line(door.without_door_url(entry.trim_end()));
            }
        }
        ToolCommand::Show { name } => {
            let tool = door
                .list()
                .await?
                .into_iter()
                .find(|tool| tool.name == name)
                .ok_or_else(|| anyhow!("That tool isn't available in this chat."))?;
            print_line(door.without_door_url(&serde_json::to_string_pretty(&tool.input_schema)?));
        }
        ToolCommand::Call {
            name,
            args,
            args_file,
            json: raw_json,
        } => {
            let arguments = read_arguments(args, args_file)?;
            let result = door
                .request("tools/call", json!({"name": name, "arguments": arguments}))
                .await?;
            if result["isError"] == true {
                let text = text_blocks(&result).collect::<Vec<_>>().join("\n");
                return Err(if text.is_empty() {
                    anyhow!("The chat tool returned an error.")
                } else {
                    anyhow!(door.without_door_url(&text))
                });
            }
            if raw_json {
                print_line(door.without_door_url(&serde_json::to_string(&result)?));
            } else {
                for text in text_blocks(&result) {
                    print_line(door.without_door_url(text));
                }
            }
        }
    }
    Ok(())
}
