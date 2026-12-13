//! sacp 10.1's ByteStreams and Lines wait for both transport actors. The
//! outgoing actor retains a live sender after input EOF, so drive its public
//! Channel directly and drop the connection (including its tasks) on exit.

use super::BioRouterAcpHandler;
use anyhow::{Context, Result};
use futures::{
    io::BufReader, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, SinkExt, StreamExt,
};
use sacp::{jsonrpcmsg::Message, AgentToClient, Channel};
use std::time::Duration;
use tokio_tungstenite::{tungstenite::Message as Frame, WebSocketStream};

fn decode(line: &[u8]) -> Result<Message, sacp::Error> {
    // sacp's default parse error includes the original line, possibly a credential.
    let mut value: serde_json::Value =
        serde_json::from_slice(line).map_err(|_| sacp::Error::parse_error())?;
    if value.get("method").is_some() {
        // jsonrpcmsg's untagged enum can misread a request with scalar
        // params as a response. Preserve its ID and let dispatch reject
        // the missing parameter object, without forwarding the value.
        if let Some(params) = value
            .get_mut("params")
            .filter(|params| !params.is_object() && !params.is_array())
        {
            *params = serde_json::Value::Null;
        }
        serde_json::from_value(value).map(Message::Request)
    } else if value.get("result").is_some() || value.get("error").is_some() {
        serde_json::from_value(value).map(Message::Response)
    } else {
        return Err(sacp::Error::invalid_request());
    }
    .map_err(|_| sacp::Error::invalid_request())
}

async fn run(
    handler: BioRouterAcpHandler,
    channel: Channel,
    transport: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    let server = AgentToClient::builder()
        .name("biorouter-acp")
        .with_handler(handler)
        .serve(channel);
    tokio::select! {
        result = server => Ok(result?),
        result = transport => result,
    }
}

pub(super) async fn serve<R, W>(handler: BioRouterAcpHandler, read: R, mut write: W) -> Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (channel, Channel { tx, mut rx }) = Channel::duplex();
    let (eof, mut total) = tokio::sync::oneshot::channel();
    let incoming = async move {
        let mut lines = BufReader::new(read).lines();
        let mut requests = 0usize;
        while let Some(line) = lines.next().await {
            let message = decode(line?.as_bytes());
            let expects_reply = match &message {
                Ok(Message::Request(request)) => request.id.is_some(),
                Ok(Message::Response(_)) => false,
                Err(_) => true,
            };
            if expects_reply {
                requests += 1;
            }
            tx.unbounded_send(message)
                .map_err(|_| anyhow::anyhow!("ACP input channel closed"))?;
        }
        Ok::<_, anyhow::Error>(requests)
    };
    let outgoing = async move {
        let mut replies = 0usize;
        let mut expected = None;
        loop {
            let message = tokio::select! {
                biased;
                count = &mut total, if expected.is_none() => {
                    expected = Some(count?);
                    continue;
                }
                message = rx.next() => message.context("ACP output channel closed")??,
                // Flush already queued notifications following the last reply.
                _ = std::future::ready(()), if expected == Some(replies) => return Ok(()),
            };
            let mut bytes = serde_json::to_vec(&message)?;
            bytes.push(b'\n');
            write.write_all(&bytes).await?;
            write.flush().await?;
            if matches!(message, Message::Response(_)) {
                replies += 1;
            }
        }
    };
    run(handler, channel, async move {
        tokio::pin!(outgoing);
        let count = tokio::select! {
            count = incoming => count?,
            result = &mut outgoing => return result,
        };
        // A pipe can close its write end before reading any replies. Bound
        // the drain in case a prompt is awaiting permission from a gone peer.
        let _ = eof.send(count);
        tokio::time::timeout(Duration::from_secs(30), outgoing)
            .await
            .context("Timed out draining ACP replies after EOF")?
    })
    .await
}

pub(super) async fn serve_ws(
    handler: BioRouterAcpHandler,
    mut ws: WebSocketStream<tokio::net::TcpStream>,
) -> Result<()> {
    let (channel, Channel { tx, mut rx }) = Channel::duplex();
    run(handler, channel, async move {
        loop {
            tokio::select! {
                frame = ws.next() => {
                    let message = match frame.transpose()? {
                        Some(Frame::Text(text)) => decode(text.as_bytes()),
                        Some(Frame::Binary(bytes)) => decode(&bytes),
                        Some(Frame::Close(_)) => {
                            // Tungstenite queues the close acknowledgment on read.
                            ws.flush().await?;
                            return Ok(());
                        }
                        None => return Ok(()),
                        _ => continue,
                    };
                    tx.unbounded_send(message).map_err(|_| anyhow::anyhow!("ACP input channel closed"))?;
                }
                message = rx.next() => {
                    let message = message.context("ACP output channel closed")??;
                    ws.send(Frame::text(serde_json::to_string(&message)?)).await?;
                }
            }
        }
    }).await
}
