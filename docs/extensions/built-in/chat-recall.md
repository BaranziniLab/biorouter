# Chat Recall capability

> **What this is.** User guide to the built-in Chat Recall capability: searching your past session history by keyword or session ID so BioRouter can pull earlier context into the current conversation.
> **Status:** Current.
> **Audience:** end users.

The Chat Recall capability lets BioRouter search across your saved session history. When you reference past work, or ask a question that needs historical context, BioRouter searches for relevant conversations or loads a summary of a specific session — you do not have to invoke it explicitly.

Search runs entirely against session history stored on your own machine, under `~/.config/biorouter/sessions/` (a SQLite database). Nothing is sent to a remote search service, and sessions from other machines or other users are not visible. What it finds goes to the model of the chat that asked, like any other tool result.

Chat Recall is on by default in new chats. It stays off when your settings already list it as off. Chats that are already open keep their own tools. Chat Recall can search chat history independently of [suggested memory review](memory.md#review-suggested-memories).

## Configuration

To change the default for new chats, use the Chat Recall switch under **Settings → Advanced → New chats start with**. In the terminal, run `biorouter configure`, choose **Toggle Extensions**, and switch `chatrecall` on or off.

Version 1.96.0 and earlier shipped Chat Recall off. Saving any extension setting in one of those versions could write that into your settings, even if you never chose it. If Chat Recall is missing from new chats after an update, check its switch.

## Which chats it finds

- **On a public model**, a chat finds only public chats.
- **On a private model**, a chat can also find private chats. A chat that reads a private chat becomes private itself. Chats that hold another institution's data are left out, unless the model runs on this computer.

These rules apply while privacy tiers are on. A public chat can still hold sensitive text, and its text can reach whichever model a later chat uses. Read [data privacy and protected health information](../../security/data-privacy-and-phi.md) before you work with such data.

## Available tool

The capability registers a single tool.

| Tool | Description |
|------|-------------|
| `chatrecall` | Search past chat, or load session summaries. In **search mode** (a `query`) it returns messages grouped by session, best match first, each clipped to an excerpt; `limit` caps *messages*, not sessions. Date filters compare exact instants against when a message was written, so `before_date: '…T00:00:00Z'` stops at midnight rather than covering that day. In **load mode** (a `session_id`) it returns the first and last few messages of that session, each clipped to a longer excerpt. |

You can obtain session IDs from the [CLI command reference](../../cli/command-reference.md).

## Example usage

Ask BioRouter to find recent conversations about a topic.

### BioRouter prompt

```text
What did we discuss about the cohort QC pipeline last week?
```

### BioRouter output

> **Note.** The transcript below is an illustration. Its session titles and dates are made up.

I found discussions about the cohort QC pipeline in your recent sessions. Here's what we covered:

**Cohort QC Pipeline Discussions - Last Week**

#### Session: Fix QC filtering scripts (Nov 26, 2024)

**Working Dir:** /projects/cohort-study

We debugged a quality-control step that was dropping more samples than expected. The key points were:

- The filter was excluding samples with missing values in an optional biomarker column
- We added conditional logic to skip the filter when the column is absent
- Re-ran the pipeline locally and committed the fix

#### Session: Cohort schema updates (Nov 27, 2024)

**Working Dir:** /projects/cohort-study

We discussed adding a derived eligibility flag:

- Planned to add a new `meets_inclusion_criteria` field to the cohort table
- Discussed whether to default it to false until criteria are evaluated
- Created the script to populate the new field

Both sessions were focused on safely refining the cohort dataset. Would you like me to load the full details from either of these sessions?

## Compatibility caveat

> **Note.** Compacted sessions from BioRouter versions prior to v1.14.0 may not be searchable, because conversation history is stored differently from that release onwards. If your installation has never run a pre-v1.14.0 release, this does not apply.

## Related documentation

- [Sessions](../../getting-started/managing-sessions.md) — how sessions are created, stored and resumed, and where the SQLite history lives.
- [CLI command reference](../../cli/command-reference.md) — the `session` subcommands that list sessions and reveal their IDs.
- [Extensions and skills guide](../extensions-and-skills-guide.md) — how to enable, disable and configure extensions generally.
- [Memory capability](memory.md) — the complementary way to carry knowledge forward, by teaching BioRouter facts rather than searching old chats.
