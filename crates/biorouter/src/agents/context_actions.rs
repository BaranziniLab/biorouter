use super::*;
use crate::agents::context_tool::{ContextAction, PendingContextAction};
use crate::context_mgmt::{compact_messages_with_notes, context_usage, OverflowRecovery};

pub(super) struct ContextActionContext<'a> {
    pub(super) session_config: &'a SessionConfig,
    pub(super) working_dir: &'a std::path::Path,
    pub(super) conversation: &'a mut Conversation,
    pub(super) basis: &'a mut RewriteBasis,
    pub(super) provider: &'a Arc<dyn Provider>,
    pub(super) system_prompt: &'a str,
    pub(super) tools: &'a [Tool],
    pub(super) budget: &'a mut BudgetTracker,
    pub(super) reply_started: std::time::Instant,
    pub(super) rebuilt_for_effort: bool,
    pub(super) cancel_token: Option<&'a CancellationToken>,
    pub(super) signed_replay: bool,
    pub(super) offered: bool,
    pub(super) can_read_saved_output: bool,
}

#[derive(Default)]
pub(super) struct ContextActionOutcome {
    pub(super) events: Vec<AgentEvent>,
    pub(super) compacted: bool,
}

fn may_apply(
    offered: bool,
    signed_replay: bool,
    cancel_token: Option<&CancellationToken>,
) -> Result<(), &'static str> {
    if cancel_token.is_some_and(CancellationToken::is_cancelled) {
        return Err("The turn was cancelled.");
    }
    if !offered {
        return Err("Context tools are no longer available.");
    }
    if signed_replay {
        return Err("Context changes are unavailable during signed reasoning replay.");
    }
    Ok(())
}

fn pinned_note(note: String, id: &str) -> Message {
    named(Message::assistant().with_text(note)).with_context_pin_id(id.to_string())
}

fn unpin_note(
    history: &Conversation,
    id: &str,
    context_limit: usize,
) -> Result<Conversation, &'static str> {
    use crate::context_mgmt::pins::{select_pins, PinLimits};

    let selection = select_pins(history.messages(), PinLimits::from_config(context_limit));
    let mut messages = history.messages().clone();
    let note = messages
        .iter_mut()
        .enumerate()
        .find(|(index, note)| selection.is_honoured(*index) && note.context_pin_id() == Some(id))
        .map(|(_, note)| note)
        .ok_or("The pin is no longer active in this chat.")?;
    note.metadata = note.metadata.clone().with_unpinned();
    Ok(Conversation::new_unvalidated(messages))
}

impl Agent {
    pub(super) async fn apply_context_actions(
        &self,
        actions: Vec<PendingContextAction>,
        mut context: ContextActionContext<'_>,
    ) -> ContextActionOutcome {
        let mut outcome = ContextActionOutcome::default();
        let mut feedback = Vec::new();
        let mut compact_attempted = false;
        for PendingContextAction { call_id, action } in actions {
            if context
                .cancel_token
                .is_some_and(CancellationToken::is_cancelled)
            {
                break;
            }
            let result =
                match may_apply(context.offered, context.signed_replay, context.cancel_token) {
                    Err(reason) => Err(reason),
                    Ok(()) => match action {
                        ContextAction::Compact { notes } => {
                            if std::mem::replace(&mut compact_attempted, true) {
                                Err("Only one compaction can run in each tool round.")
                            } else {
                                self.apply_requested_compaction(
                                    &mut context,
                                    notes.as_deref(),
                                    &mut outcome,
                                )
                                .await
                                .map(|()| "Compaction completed.".to_string())
                            }
                        }
                        ContextAction::Pin { note } => {
                            let mut updated = context
                                .basis
                                .raw_with_new_durable_messages(context.conversation);
                            let id = uuid::Uuid::new_v4().to_string();
                            let note = pinned_note(note, &id);
                            updated.push(note);
                            self.land_context_rewrite(&mut context, &updated, &mut outcome)
                                .await
                                .map(|()| format!("Pinned note {id}."))
                        }
                        ContextAction::Unpin { id } => {
                            let raw = context
                                .basis
                                .raw_with_new_durable_messages(context.conversation);
                            match unpin_note(
                                &raw,
                                &id,
                                context.provider.get_model_config().context_limit(),
                            ) {
                                Ok(updated) => self
                                    .land_context_rewrite(&mut context, &updated, &mut outcome)
                                    .await
                                    .map(|()| "Unpinned note.".to_string()),
                                Err(reason) => Err(reason),
                            }
                        }
                        ContextAction::Drop { result_id } => {
                            crate::context_mgmt::elision::drop_result(
                                &self.config.session_manager,
                                &context.session_config.id,
                                context.conversation,
                                context.working_dir,
                                context.can_read_saved_output,
                                &result_id,
                            )
                            .await
                            .map(|()| "Saved and elided the tool result.".to_string())
                            .map_err(|_| "The tool result could not be elided.")
                        }
                    },
                };
            let text = match result {
                Ok(text) => text,
                Err(reason) => {
                    outcome
                        .events
                        .push(AgentEvent::Message(inline_notice_user_only(reason)));
                    reason.to_string()
                }
            };
            feedback.push(serde_json::json!({ "call_id": call_id, "outcome": text }));
        }
        if !feedback.is_empty()
            && !context
                .cancel_token
                .is_some_and(CancellationToken::is_cancelled)
        {
            let message = model_only_user_text_with_new_id(format!(
                "Outcomes of queued context operations: {}",
                serde_json::Value::Array(feedback)
            ));
            match persist_iteration_messages(
                &self.config.session_manager,
                &context.session_config.id,
                Conversation::new_unvalidated(vec![message]),
            )
            .await
            {
                Ok(rows) => {
                    if let Some(event) =
                        named_but_never_yielded(rows.iter(), NeverYielded::ModelOnly)
                    {
                        outcome.events.push(event);
                    }
                    for row in rows {
                        context.conversation.push(row);
                    }
                }
                Err(_) => outcome
                    .events
                    .push(AgentEvent::Message(inline_notice_user_only(
                        "Could not store context operation outcomes.",
                    ))),
            }
        }
        outcome
    }

    async fn land_context_rewrite(
        &self,
        context: &mut ContextActionContext<'_>,
        replacement: &Conversation,
        outcome: &mut ContextActionOutcome,
    ) -> Result<(), &'static str> {
        may_apply(context.offered, context.signed_replay, context.cancel_token)?;
        let id = &context.session_config.id;
        let raw = context
            .basis
            .raw_with_new_durable_messages(context.conversation);
        let (replaced, stored) = self
            .config
            .session_manager
            .replace_conversation_preserving_tail(id, replacement, context.basis.revision, &raw)
            .await
            .map_err(|_| "Could not store the context change.")?;
        if !replaced.stored() {
            return Err("Chat history changed before the context operation could be stored.");
        }
        let stored = self.reseed_basis(id, context.basis, stored).await;
        *context.conversation = carry_explicit_resource_context(
            context.conversation,
            crate::conversation::without_bedrock_reasoning(&stored),
        );
        outcome.events.push(AgentEvent::HistoryReplaced(stored));
        Ok(())
    }

    async fn apply_requested_compaction(
        &self,
        context: &mut ContextActionContext<'_>,
        notes: Option<&str>,
        outcome: &mut ContextActionOutcome,
    ) -> Result<(), &'static str> {
        let session_config = context.session_config;
        let id = &session_config.id;
        self.charge_decision_spend(id, context.budget);
        if self.usage_limit_reply.stopped()
            || self.usage_limit_hold(id).await.is_some()
            || context
                .budget
                .snapshot_at(context.reply_started.elapsed())
                .fraction
                >= 1.0
        {
            return Err("Compaction is unavailable while the chat or reply is at its usage limit.");
        }
        let session = self
            .config
            .session_manager
            .get_session(id, false)
            .await
            .map_err(|_| "Could not read the current context limits.")?;
        let usage = context_usage(
            context.provider.as_ref(),
            context.conversation,
            &session,
            context.system_prompt,
            context.tools,
        )
        .await
        .map_err(|_| "Could not size the current context.")?;
        if usage.fixed_over_trigger {
            return Err("The system prompt and tools already fill the compaction budget.");
        }
        self.check_crew_before_request(id, context.provider, context.rebuilt_for_effort)
            .await
            .map_err(|_| "The current provider is unavailable for compaction in this chat.")?;
        may_apply(context.offered, context.signed_replay, context.cancel_token)?;
        self.fire_compaction_hook(
            crate::hooks::HookEvent::PreCompact,
            id,
            context.working_dir,
            "manual",
            Some("mid_turn"),
        );
        let raw = context
            .basis
            .raw_with_new_durable_messages(context.conversation);
        let computed = compact_messages_with_notes(
            context.provider.as_ref(),
            &raw,
            OverflowRecovery::Compact,
            notes,
        )
        .await;
        let (result, usages) = match computed {
            Ok((compacted, usage)) => {
                let result =
                    if may_apply(context.offered, context.signed_replay, context.cancel_token)
                        .is_ok()
                    {
                        let replacement = self.with_saved_tool_outputs(id, &raw, compacted).await;
                        self.land_context_rewrite(context, &replacement, outcome)
                            .await
                    } else {
                        Err("The turn was cancelled.")
                    };
                (result, Some(usage))
            }
            Err(error) => (
                Err("Compaction did not complete."),
                crate::context_mgmt::spent_usage_of(&error).cloned(),
            ),
        };
        if let Some(usage) = usages {
            for request in usage.requests() {
                self.record_budget_usage(context.budget, request).await;
            }
            let provider_name = context.provider.get_name();
            if result.is_ok() {
                if let Err(error) = crate::agents::reply_parts::apply_compaction_metrics(
                    &self.config.session_manager,
                    session_config,
                    &usage,
                    true,
                    &crate::session::session_manager::compaction_event_key(),
                    Some(provider_name.to_string()),
                )
                .await
                {
                    warn!("Could not record requested compaction usage for session {id}: {error}");
                }
            } else {
                crate::context_mgmt::record_unapplied_compaction_usage(
                    &self.config.session_manager,
                    id,
                    provider_name,
                    &usage,
                )
                .await;
            }
        }
        self.fire_compaction_hook(
            crate::hooks::HookEvent::PostCompact,
            id,
            context.working_dir,
            "manual",
            Some("mid_turn"),
        );
        if let Some(state) = self.current_token_state(id).await {
            outcome.events.push(AgentEvent::TokenUsage(state));
        }
        outcome.compacted |= result.is_ok();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::MessageMetadata;

    #[test]
    fn only_the_addressed_host_stamped_note_is_unpinned() {
        let foreign = named(Message::assistant().with_text("work"))
            .with_metadata(MessageMetadata::default().with_pinned());
        let foreign_id = foreign.id.clone().unwrap();
        let owned = pinned_note("work".to_string(), "host-note");
        let owned_id = owned.context_pin_id().unwrap().to_string();
        let history = Conversation::new_unvalidated(vec![foreign, owned]);
        assert!(unpin_note(&history, &foreign_id, 200_000).is_err());
        let changed = unpin_note(&history, &owned_id, 200_000).unwrap();
        assert!(changed.messages()[0].metadata.pinned);
        assert!(!changed.messages()[1].metadata.pinned);
        assert_eq!(changed.messages()[1].content, history.messages()[1].content);
        assert!(unpin_note(&changed, &owned_id, 200_000).is_err());
    }

    #[test]
    fn compaction_prefix_keeps_host_pin_in_reply_normalizers() {
        let note = pinned_note("Use the existing scale".to_string(), "host-note");
        let history = Conversation::new_unvalidated(vec![
            Message::user()
                .with_text("Earlier question")
                .with_visibility(true, false),
            note.clone(),
            Message::user()
                .with_text("Summary of the earlier exchange")
                .agent_only()
                .with_harness_provenance(ProvenanceKind::HarnessCompaction),
            Message::user().with_text("Keep going"),
        ]);

        let full = crate::conversation::fix_conversation(history.clone()).0;
        let incremental = crate::conversation::SharedNormalizer::default()
            .normalize(history)
            .0;
        for normalized in [full, incremental] {
            assert_eq!(
                normalized.iter().find(|message| message.is_agent_visible()),
                Some(&note)
            );
        }
    }

    #[test]
    fn revocation_and_cancellation_block_later_operations() {
        let cancel = CancellationToken::new();
        assert!(may_apply(true, false, Some(&cancel)).is_ok());
        assert!(may_apply(false, false, Some(&cancel)).is_err());
        assert!(may_apply(true, true, Some(&cancel)).is_err());
        cancel.cancel();
        assert!(may_apply(true, false, Some(&cancel)).is_err());
    }
}
