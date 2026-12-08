# Model setup

> **What this is.** The built-in capability that lets a chat see your models and, on a card you answer, set them up and choose them.
> **Status:** Current.
> **Audience:** People who set up providers and choose models, and maintainers of the capability.

Model setup is on for new chats. Its switch is in **Settings > Chat > Capabilities**, and existing chats keep the tools they started with. If you already have an extension of your own named `models`, it keeps working as it did and Model setup is not offered. It gives a chat two tools:

- `models__read` reads what is set up, and never sends a request to a provider.
- `models__change` makes a change, and every change except `describe` waits for you on a card in the chat.

The model never sees a key. When a provider needs one, the card it opens has a password box, and what you type there goes straight to this computer's credential store, the same way an extension's credential card does.

## What the agent can read

`models__read` takes an `action`:

| Action | What it returns |
|---|---|
| `describe` | The actions and their parameters. |
| `status` | One row per chat provider, coding agent, decision model and speech model that is set up, with where its key goes and its last check. `include_unconfigured: true` adds the ones that are not set up. |
| `models` | A provider's models, from its own catalog and Biorouter's shipped list, without asking the provider. |
| `chat` | This chat's model, whether the chat is private, and the set-up models it may switch to. |
| `checks` | The progress of one running check, by its `job_id`. |
| `accounts` | Every account of every provider, and each main account that is set up: its id, name, state, plan and a short hint of its address, from the last check only. Reading it never starts a Claude Code or Codex check, so an account nobody checked reads `not_checked`. No folder and no full address, ever. |

A chat on a public model reads private providers by name and state only: no address, no account detail and no check steps. Its `models` read of a private provider gives the provider's name only, not its default model or its model list. The same rule applies to a chat through a coding agent, whose model sits outside Biorouter.

## What the agent can change

`models__change` takes an `action`, and each one opens a card that says what will change, the provider's tier and institution, and the address its key goes to. A card that names a model states that model's tier, which can differ from its provider's: an Ollama cloud model (a tag ending in `cloud`) is public because Ollama sends it to ollama.com, and a private provider whose address is changed to one outside this computer, or outside UCSF's gateway for Versa, is public.

| Action | The card | What happens on Allow |
|---|---|---|
| `set_up_provider` | The provider's credential card: its key in a password box, its address and other settings in clear, prefilled with the saved value or the provider's default. A line warns when the address is not the provider's default. | Biorouter checks the key with the provider before saving it. A refused key leaves the card open with a short note, and nothing is saved. An address that does not answer offers **Save anyway** and **Try again**. After a save, the provider's models are checked. |
| `check` | The models to check, each with its tier and where its key goes. | A few short requests to each model. While it runs, the tool's row says which model and step it is on and lists each model started; when it ends, the row lists what it found, with the fix for any failure, as the [Models page](../../desktop-ui/models-page.md#from-a-chat) does. |
| `switch_chat` | The new model, its tier, any institution warning, and a line saying that Biorouter Copilot's and the Biorouter Browser's permission in this chat ends. | The new model answers your next message. A switch a private chat may not make is refused with the same sentence the model menu shows. |
| `set_default` | The model new chats start on. | Saved for new chats; open chats keep their model. |
| `set_worker` | The model subagents run on unless a spawn names another, or `clear: true` for the chat's own model. | Saved as the default worker model. |
| `set_crew_task_model` | The model Crew tasks start on, or `same_as_new_chats: true`. | Saved as Models > In use > Crew task model does. |
| `remove_provider_key` | The provider and what stops working without its key. | The provider's saved keys are removed from the credential store. |
| `install` | An install card for Claude Code, Codex, Ollama or Node.js: the install command and where it runs. | Nothing runs until you press **Install** on the card, which runs the command shown. The chat checks for the tool every few seconds and carries on once it is found. **Not now** leaves it. |
| `sign_in` | A sign-in card for Claude Code or Codex: the vendor's own sign-in command and a terminal to run it in. With `account`, the card names that account and its **Sign in** opens Biorouter's terminal on its command; no card when it is already signed in. | You sign in in the terminal; the card never signs in for you. The chat carries on once the agent reports you signed in. |
| `add_account` | A provider and a name. For a provider with a key, its credential card with **Name** first; for Claude Code or Codex, a card saying Biorouter keeps the account in its own folder and you sign in next. | The account is saved under its name, never over the main account. A Claude Code or Codex account then opens its sign-in card. |
| `rename_account` | The account and the new name, in full. | Only the name changes; chats and settings that use the account stay as they are. |
| `sign_out` | A stored Claude Code or Codex account. | The vendor's own sign-out runs for that account's folder. A main account is refused before any card. |
| `remove_account` | A stored account and what stops working. | A Claude Code or Codex account is signed out first, then removed. Refused while it is the default, worker or Crew task model, and for a main account. |
| `download_local` | A model from Biorouter's catalog, its download size and the runtime, Ollama or Llama Server. | The model downloads on this computer, with progress in the tool's row. Stop ends an Ollama download, and Ollama keeps what it downloaded. |
| `install_decision_model` | A decision model from the installable list, its size and its runtime. | It installs as **Models** > **Decision models** does. |
| `install_speech_model`, `select_speech_model` | A speech model for dictation. | It installs, or becomes dictation's model from the next recording. Your Allow is the proof the Speech models page asks for, so it is not asked again; a managed policy, the engine and the catalog still decide, as they do there. |

`set_up_provider` also takes an account id (`openai@work`, from the `accounts` read) and edits that account only; `remove_provider_key` refuses an account id and names `remove_account`. Accounts are explained in [Several accounts](../../providers/several-accounts.md).

An install or sign-in card waits up to 15 minutes. It shows its buttons only while the chat's turn runs; read back later, it shows one line. The **Install** button is offered only where it would run on the computer Biorouter runs on: with an external backend, or for a command that needs `sudo` (Ollama on Linux), the card shows the command to run in a terminal instead, and for Ollama on macOS and Windows it opens the download page. In the terminal's shared chat, the card's command is printed and runs only after you answer yes. A download names only a model in Biorouter's catalog, only into an Ollama on this computer; any other model is refused with the `ollama pull` command to run yourself.

A model name the agent passes must be one word of at most 200 characters, with no spaces, brackets, commas or quotes; anything else opens no card. One card is open at a time in a chat, and a second change asked for while it is open is refused. If an address changes while a card is open, nothing is changed and the agent says so. If you stop the chat while a card is open, the card closes and nothing is changed. Claude Code and Codex sign in with their own command-line tools, so Biorouter keeps no key for them and `set_up_provider` says where to sign in.

## Where the change tool is offered

The change tool needs a card that only you can answer, so it is offered only in your own chats in the desktop app. Everywhere else the chat reads and names the place to make the change:

- An app's chat, a subagent and a scheduled run get neither tool.
- A chat in the terminal (`biorouter session`) reads only, and the agent names `biorouter models setup <provider>`, which asks for the key at a hidden prompt and then checks it ([command reference](../../cli/command-reference.md)).
- A `biorouter serve` page reads only, and the agent names the Models page in that browser. Downloads and installs are refused there too, with the command to run on the server.
- A tool call over HTTP (`POST /agent/call_tool`) is refused, because a card needs a running turn.

## The composer warns about keys

When a message you are about to send holds something shaped like a provider key (an Anthropic, OpenAI, Google, Groq, xAI or AWS key), the composer holds it with one line and **Send anyway**, whether you send it, queue it while a turn runs or add it to the running turn. Editing a message you sent or one waiting in the queue asks the same way. A key sent as a message is saved in the chat and the model reads it; ask the chat to set up the provider and type the key into its card instead. The decision is yours, and **Send anyway** sends the message as you wrote it.

## Example

You can say, "Set up OpenAI for me." The agent calls `models__change` with `set_up_provider` and `openai`. A card opens in the chat that names OpenAI as public and says it sends requests to `api.openai.com`, with a password box for the key. You type the key and choose **Save and continue**. Biorouter checks it with OpenAI, saves it, and checks OpenAI's models; the agent reports the result in one line per model.

Then you can say, "Switch this chat to OpenAI." The agent calls `switch_chat` with one of OpenAI's models, and the card says the chat will use OpenAI from your next message.

## Related documentation

- [Built-in capabilities](README.md)
- [The Models page](../../desktop-ui/models-page.md)
- [Model setup design](../../providers/model-setup.md)
- [Command reference](../../cli/command-reference.md)
- [Several accounts](../../providers/several-accounts.md)
- [Secret storage](../../security/secret-storage.md)
- [Privacy tiers](../../security/privacy-tiers.md)
