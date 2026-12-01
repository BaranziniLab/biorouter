use super::{
    entry_view, is_secret, json_body, msg_same_letters, on_store, policy_allows_writes, reach_of,
    read_chat, read_chat_identity, session_reach, shared_store, store, warm_after_write,
    write_failed, AddOutcome, Answer, AppState, Arc, BiasPolicy, Bytes, BytesRejection,
    Deserialize, DictionaryBias, DictionaryEntryAnswer, DictionaryError, DictionaryErrorBody,
    DictionaryMatch, DictionaryStore, DictionaryTermKind, DictionaryWrite, EntryTier, HeaderMap,
    HttpCaller, IntoResponse, Json, NewTerm, Response, RowAffiliation, Serialize, State,
    StatusCode, StoreError, ToSchema, MAX_JSON_BYTES,
};
use biorouter::dictation::history::{HistoryEntry, Surface};

use crate::routes::dictation_history;

/// `POST /dictionary/entries`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, ToSchema)]
pub struct DictionaryAddRequest {
    pub written: String,
    #[serde(default)]
    pub spoken_forms: Vec<String>,
    #[serde(default)]
    pub kind: Option<DictionaryTermKind>,
    #[serde(default)]
    pub note: Option<String>,
    /// **Only in private chats.** On a daemon with no key, refused without private
    /// standing (MSG-DICTIONARY-HOST-PRIVATE); there every term is stamped with the
    /// caller's standing.
    #[serde(default)]
    pub private: bool,
    #[serde(default, rename = "match")]
    pub match_policy: Option<DictionaryMatch>,
    #[serde(default)]
    pub bias: Option<DictionaryBias>,
    #[serde(default)]
    pub context_cues: Vec<String>,
    /// The chat the add started in (the context menu's **Add to Biorouter dictionary…**):
    /// a private row takes its institutions (O-36), read after `session_reach` admits
    /// the caller.
    #[serde(default)]
    pub origin_session_id: Option<String>,
    /// Resolve a word selected from dictation History against that entry at submission.
    #[serde(default)]
    pub origin_dictation_id: Option<String>,
    /// The person saw the private dictation warning and chose a public term.
    #[serde(default)]
    pub history_public_confirmed: bool,
    /// The add started in a chat the renderer could not resolve (a shared transcript): a
    /// private row's institutions are unknown, `[]`.
    #[serde(default)]
    pub origin_unresolved: bool,
}

fn missing_dictation_source() -> DictionaryError {
    DictionaryError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        dictation_history::MSG_HISTORY_NOT_FOUND,
    )
}

async fn dictionary_add_origin(
    state: &AppState,
    headers: &HeaderMap,
    caller: &HttpCaller,
    request: &DictionaryAddRequest,
    tier: EntryTier,
) -> Answer<(Option<HistoryEntry>, Option<RowAffiliation>)> {
    // The person's add with no chat carries no institution; one inside a chat takes the
    // chat's; one the renderer could not place carries the unknown value (O-36).
    let history_entry = if let Some(id) = request.origin_dictation_id.as_deref() {
        Some(
            dictation_history::visible_entry(caller, id)
                .await
                .map_err(|_| missing_dictation_source())?,
        )
    } else {
        None
    };
    let affiliation = if !tier.is_private() {
        None
    } else if let Some(entry) = &history_entry {
        match (&entry.session_id, entry.session_incarnation) {
            (Some(session), Some(incarnation)) => {
                match read_chat_identity(state, session, headers, Some(incarnation)).await {
                    Some(chat) => chat.institutions(),
                    None => Some(RowAffiliation::unknown()),
                }
            }
            _ if entry.tier.is_private()
                && matches!(entry.surface, Surface::Composer | Surface::Terminal) =>
            {
                Some(RowAffiliation::unknown())
            }
            _ => None,
        }
    } else if let Some(origin) = request.origin_session_id.as_deref() {
        match read_chat(state, origin, headers).await {
            Some(chat) => chat.institutions(),
            None => Some(RowAffiliation::unknown()),
        }
    } else if request.origin_unresolved {
        Some(RowAffiliation::unknown())
    } else {
        None
    };
    Ok((history_entry, affiliation))
}

#[utoipa::path(
    post,
    path = "/dictionary/entries",
    request_body = DictionaryAddRequest,
    responses(
        (status = 201, description = "A new row", body = DictionaryEntryAnswer),
        (status = 200, description = "The row already exists in the stamp tier; created is false", body = DictionaryEntryAnswer),
        (status = 403, description = "agent (MSG-DICTIONARY-AGENT), host_private (MSG-DICTIONARY-HOST-PRIVATE) or policy (MSG-POLICY)", body = DictionaryErrorBody),
        (status = 409, description = "cap (MSG-DICTIONARY-CAP)", body = DictionaryErrorBody),
        (status = 422, description = "A validation code", body = DictionaryErrorBody),
        (status = 503, description = "unreadable (MSG-DICTIONARY-FILE)", body = DictionaryErrorBody),
    )
)]
pub async fn add_dictionary_entry(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Response> {
    let caller = session_reach::http_caller(&headers).await;
    let request: DictionaryAddRequest = json_body(body, MAX_JSON_BYTES)?;
    // Judged from the request alone, before any row is read (oracle rule 1).
    caller.authorizes_dictionary_write(
        &DictionaryWrite::Entries {
            private: request.private,
        },
        None,
    )?;
    policy_allows_writes()?;
    if std::iter::once(&request.written)
        .chain(&request.spoken_forms)
        .chain(&request.context_cues)
        .any(|text| is_secret(text))
    {
        return Err(DictionaryError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            store::ValidationCode::SecretShaped.as_str(),
            store::ValidationCode::SecretShaped.message(),
        ));
    }
    let chosen = if request.private {
        EntryTier::Private
    } else {
        EntryTier::Public
    };
    let tier = caller.dictionary_write_stamp(chosen, None);
    let (history_entry, affiliation) =
        dictionary_add_origin(&state, &headers, &caller, &request, tier).await?;
    let term = NewTerm {
        spoken_forms: request.spoken_forms,
        kind: request.kind.map(Into::into),
        match_policy: request.match_policy.map(Into::into),
        bias: request.bias.map_or(BiasPolicy::Auto, Into::into),
        context_cues: request.context_cues,
        note: request.note,
        affiliation,
        ..NewTerm::person(request.written, tier)
    };
    let reach = reach_of(&caller);
    let standing = caller.dictation_standing().is_private();
    // The answer's row is the one this write left, read under the store's lock, so a
    // row the terminal moves to the other tier right after is never shown as it is then.
    let write = move |store: &DictionaryStore| -> Result<_, StoreError> {
        let (outcome, entry) = store.write(|file| {
            let outcome = file.add(term, reach, store::schema::now())?;
            let entry = match &outcome {
                AddOutcome::Created { id, .. } | AddOutcome::Exists { id } => {
                    file.find(id).cloned()
                }
                AddOutcome::Skipped => None,
            };
            Ok((outcome, entry))
        })?;
        Ok((outcome, entry, store.view()?))
    };
    let confirmed = request.history_public_confirmed;
    let (outcome, entry, view) = if let Some(selected) = history_entry {
        tokio::task::spawn_blocking(move || {
            dictation_history::shared_history().with_entry_locked(&selected.id, |current| {
                let row = current.filter(|row| caller.lists_dictation_history_entry(row.tier)
                    && row.session_id == selected.session_id && row.session_incarnation == selected.session_incarnation)
                    .ok_or_else(missing_dictation_source)?;
                if !tier.is_private() && row.tier.is_private() && !confirmed {
                    return Err(DictionaryError::new(StatusCode::CONFLICT, "private_history_source",
                        "This word came from a private dictation. Making it public lets it appear when you dictate into chats on public models."));
                }
                write(&shared_store()).map_err(DictionaryError::from)
            }).map_err(|_| DictionaryError::from(write_failed()))?
        }).await.map_err(|_| DictionaryError::from(write_failed()))??
    } else {
        on_store(write).await?
    };

    warm_after_write();
    let (created, warning) = match outcome {
        AddOutcome::Created { same_letters, .. } => {
            (true, same_letters.as_deref().map(msg_same_letters))
        }
        AddOutcome::Exists { .. } => (false, None),
        // A person's add passes tombstones and caps refuse; nothing else skips it.
        AddOutcome::Skipped => return Err(DictionaryError::from(write_failed())),
    };
    let entry = entry.ok_or_else(|| DictionaryError::from(write_failed()))?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(DictionaryEntryAnswer {
            entry: entry_view(&entry, &view, standing),
            created,
            warning,
        }),
    )
        .into_response())
}
