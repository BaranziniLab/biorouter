//! Keep the original request context until validation succeeds. Returning a
//! decode error to sacp's incoming actor would close the entire connection.

use super::BioRouterAcpHandler;
use rmcp::serde::Deserialize;
use sacp::schema::{
    AuthenticateRequest, AuthenticateResponse, CancelNotification, InitializeRequest,
    LoadSessionRequest, NewSessionRequest, PromptRequest, ProtocolVersion, SessionId,
};
use sacp::{AgentToClient, Error, Handled, JrConnectionCx, MessageCx, UntypedMessage};
use serde_json::{json, Value};

type Connection = JrConnectionCx<AgentToClient>;

fn invalid(field: &'static str) -> Error {
    Error::invalid_params().data(json!({ "field": field }))
}

fn string<'a>(params: &'a Value, field: &'static str) -> Result<&'a str, Error> {
    params[field].as_str().ok_or_else(|| invalid(field))
}

// Only report schema names. Serde's diagnostic may include a credential or
// arbitrary user text from the offending value.
fn invalid_initialization(params: &Value) -> Error {
    let client = &params["clientInfo"];
    invalid(
        if ProtocolVersion::deserialize(&params["protocolVersion"]).is_err() {
            "protocolVersion"
        } else if client.is_object() && !client["name"].is_string() {
            "clientInfo.name"
        } else if client.is_object() && !client["version"].is_string() {
            "clientInfo.version"
        } else if !client["title"].is_null() && !client["title"].is_string() {
            "clientInfo.title"
        } else if !client["_meta"].is_null() && !client["_meta"].is_object() {
            "clientInfo._meta"
        } else {
            "clientCapabilities"
        },
    )
}

enum Open {
    New(NewSessionRequest),
    Load(LoadSessionRequest),
}

enum Request<'a> {
    Initialize(Box<InitializeRequest>),
    Authenticate,
    Open(Open),
    Prompt(PromptRequest),
    SetTitle(SessionId, &'a str),
    SetModel(SessionId, &'a str, &'a str),
}

impl<'a> Request<'a> {
    fn decode(message: &'a UntypedMessage, trusted: bool) -> Result<Self, Error> {
        let params = message.params();
        let validated = || {
            if !params.is_object() {
                return Err(invalid("params"));
            }
            if !params["_meta"].is_null() && !params["_meta"].is_object() {
                return Err(invalid("_meta"));
            }
            Ok(params)
        };
        let session_id = || string(validated()?, "sessionId").map(SessionId::new);
        let invalid_session = || {
            invalid(if params["cwd"].is_string() {
                "mcpServers"
            } else {
                "cwd"
            })
        };
        Ok(match message.method() {
            "initialize" => {
                let params = validated()?;
                if !params["clientInfo"].is_null() && !params["clientInfo"].is_object() {
                    return Err(invalid("clientInfo"));
                }
                Self::Initialize(
                    Box::<InitializeRequest>::deserialize(params)
                        .map_err(|_| invalid_initialization(params))?,
                )
            }
            "authenticate" => {
                AuthenticateRequest::deserialize(validated()?).map_err(|_| invalid("methodId"))?;
                Self::Authenticate
            }
            "session/new" => Self::Open(Open::New(
                NewSessionRequest::deserialize(validated()?).map_err(|_| invalid_session())?,
            )),
            "session/load" => {
                string(validated()?, "sessionId")?;
                Self::Open(Open::Load(
                    LoadSessionRequest::deserialize(params).map_err(|_| invalid_session())?,
                ))
            }
            "session/prompt" => {
                string(validated()?, "sessionId")?;
                Self::Prompt(PromptRequest::deserialize(params).map_err(|_| invalid("prompt"))?)
            }
            // These methods are absent or feature-gated in schema 0.10.5.
            "session/set_title" if trusted => {
                Self::SetTitle(session_id()?, string(params, "title")?)
            }
            "session/set_config_option" if trusted => Self::SetModel(
                session_id()?,
                string(params, "configId")?,
                string(params, "value")?,
            ),
            _ => return Err(Error::method_not_found()),
        })
    }
}

pub(super) fn notify_title(
    cx: &Connection,
    session_id: &SessionId,
    title: &str,
) -> Result<(), Error> {
    cx.send_notification(UntypedMessage::new(
        "session/update",
        json!({
            "sessionId": session_id,
            "update": {"sessionUpdate": "session_info_update", "title": title},
        }),
    )?)
}

fn open_session(
    handler: &BioRouterAcpHandler,
    request: Open,
    reply: sacp::JrRequestCx,
    cx: Connection,
) -> Result<(), Error> {
    // A slow MCP handshake must not hold up another turn's cancel or approval.
    let agent = handler.agent.clone();
    let connection = cx.clone();
    let client = handler.client_name.clone();
    let a2ui = handler.a2ui;
    let turn = match &request {
        Open::New(_) => None,
        Open::Load(req) => match agent.factory.turns.reserve(&req.session_id.0) {
            Ok(guard) => Some(guard),
            Err(error) => return reply.respond_with_error(error),
        },
    };
    cx.spawn(async move {
        let opened = match request {
            Open::New(req) => agent
                .on_new_session(req, client.as_deref())
                .await
                .map(|response| (response.session_id.clone(), json!(response))),
            Open::Load(req) => {
                let id = req.session_id.clone();
                agent
                    .on_load_session(
                        req,
                        turn.expect("load reserved its turn"),
                        &connection,
                        a2ui,
                    )
                    .await
                    .map(|response| (id, json!(response)))
            }
        };
        match opened {
            Ok((id, mut result)) => {
                if agent.allow_stdio_mcp {
                    let options = agent.config_options(&id).await;
                    if !options.is_null() {
                        result["configOptions"] = options;
                    }
                }
                reply.respond(result)?;
                agent.announce_dictate_command(id, &connection)
            }
            Err(error) => reply.respond_with_error(error),
        }
    })
}

pub(super) async fn dispatch(
    handler: &mut BioRouterAcpHandler,
    message: MessageCx,
    cx: Connection,
) -> Result<Handled<MessageCx>, Error> {
    let agent = &handler.agent;
    let (message, reply) = match message {
        MessageCx::Request(message, reply) => (message, reply),
        MessageCx::Notification(message) if message.method() == "session/cancel" => {
            if let Ok(cancel) = CancelNotification::deserialize(message.params()) {
                agent.on_cancel(cancel).await?;
            }
            return Ok(Handled::Yes);
        }
        // The sacp fallback sends method_not_found even without a request ID.
        MessageCx::Notification(_) => return Ok(Handled::Yes),
    };

    let trusted = agent.allow_stdio_mcp;
    match Request::decode(&message, trusted) {
        Err(error) => reply.respond_with_error(error)?,
        Ok(Request::Initialize(req)) => {
            let name = crate::naming::client_name(&req);
            let a2ui = crate::a2ui::negotiated(&req);
            // Older clients fail on an unknown SessionUpdate variant.
            let auto_title_updates = trusted
                && req
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.get("org.biorouter/session-info-update"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            reply.respond_with_result(agent.on_initialize(*req).await.map(|response| {
                handler.client_name = Some(name);
                handler.auto_title_updates = auto_title_updates;
                handler.a2ui = a2ui;
                let mut result = json!(response);
                if a2ui {
                    crate::a2ui::acknowledge(&mut result);
                }
                if trusted {
                    result["agentCapabilities"]["sessionCapabilities"]["title"] = json!({});
                }
                result
            }))?;
        }
        Ok(Request::Authenticate) => reply.respond(json!(AuthenticateResponse::new()))?,
        Ok(Request::Open(request)) => open_session(handler, request, reply, cx)?,
        Ok(Request::SetTitle(id, title)) => match agent.on_set_title(&id, title).await {
            Ok(title) => {
                reply.respond(json!({"title": title}))?;
                notify_title(&cx, &id, &title)?;
            }
            Err(error) => reply.respond_with_error(error)?,
        },
        // A model switch can wait for the active prompt. Keep the reader free
        // for the permission responses and cancellation that can finish it.
        Ok(Request::SetModel(id, config_id, value)) => {
            let agent = agent.clone();
            let (config_id, value) = (config_id.to_owned(), value.to_owned());
            cx.spawn(async move {
                reply.respond_with_result(
                    agent
                        .on_set_model(&id, &config_id, &value)
                        .await
                        .map(|options| json!({"configOptions": options})),
                )
            })?;
        }
        Ok(Request::Prompt(req)) => {
            let agent = agent.clone();
            let connection = cx.clone();
            let auto_title_updates = handler.auto_title_updates;
            let a2ui = handler.a2ui;
            let waiting = match agent.queue_prompt(&req.session_id).await {
                Ok(waiting) => waiting,
                Err(error) => {
                    reply.respond_with_error(error)?;
                    return Ok(Handled::Yes);
                }
            };
            cx.spawn(async move {
                reply.respond_with_result(
                    agent
                        .on_queued_prompt(req, &connection, auto_title_updates, waiting, a2ui)
                        .await
                        .map(|response| json!(response)),
                )
            })?;
        }
    }
    Ok(Handled::Yes)
}
