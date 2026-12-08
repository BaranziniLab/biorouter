# Several accounts

> **What this is.** How to keep more than one account of one provider in Biorouter: adding an account, naming it, signing a Claude Code or Codex account in and out, removing one, and which folder holds each account's sign-in.
> **Status:** Current.
> **Audience:** end users with two keys or two plans of one provider, such as a lab and a personal Claude plan, and maintainers who support them.

Each provider starts with one account, its main account, which you set up the usual way. You can add more accounts of the same provider beside it. Each account keeps its own key, or for Claude Code and Codex its own sign-in, and each chat keeps the account it runs on. Accounts follow the same privacy rules as any provider: a public account stays public, a private account stays private, and a private chat never switches to a public account.

## Adding an account

In **Models > Chat models**, or on the provider page, open the `⋯` menu on a provider's row and choose **Add another account**. The menu shows once the provider is set up.

- **A provider with a key** (Versa API Azure, OpenAI, Anthropic and others): the dialog asks for a **Name** and then the same fields, in the same places, as the first setup. Fields with a default sit under **Advanced**, already filled. Biorouter checks the key before it saves the account, and the key goes only to the address the dialog shows, never to the first account's address.
- **Claude Code or Codex**: the dialog asks for a **Name** only. **Add and sign in** saves the account, makes its own folder, and then shows the sign-in described below.

From a chat, ask for it in words, for example "Add a second Claude Code account named Lab". The chat opens a card you answer; nothing is added until you do. In a terminal, run:

```bash
biorouter models profile set claude_code --name Lab    # creates claude_code@lab
biorouter models profile set openai --name Work        # asks for the key, as the first setup does
```

## Naming accounts

A name is 1 to 40 letters in any script, digits, spaces, dots, hyphens or underscores. Names are unique per provider, ignoring case: "You already have a Claude Code account named Lab."

The name shows wherever you choose a model ("Claude Code (Lab)"), after the model on the chat's model chip and header ("Opus 5.5 · Lab"), and at the start of an error from that account ("Claude Code (Lab): You've hit your limit"). The main account shows as the plain provider name until you name it.

**Rename** is in the same `⋯` menu. A rename changes only the name: the account's id (`claude_code@lab`, made once from the first name), its folder, its chats and the default, worker and Crew task models that use it all stay as they are. In a terminal, `biorouter models profile rename claude_code@lab "Lab 2"`; `rename claude_code Home` names the main account.

## Signing in a Claude Code or Codex account

An account row, the account dialog and a chat's sign-in card all show the account's state, the sign-in command and a **Sign in** button:

```bash
biorouter models profile login claude_code@lab
```

1. **Sign in** opens a terminal window inside Biorouter that runs that command, which runs the vendor's own sign-in (`claude auth login` or `codex login`) for this account's folder only.
2. The vendor's tool opens your browser at Claude's or OpenAI's sign-in page. You sign in there, or paste the code the page shows into the window.
3. While the window is open, Biorouter checks this one account every 3 seconds, for up to 15 minutes. When it reads signed in, the row shows "Signed in as ada@example.com · Max".

Biorouter never sees, stores or sends the credential: the vendor's tool keeps it, in the account's folder or in the macOS Keychain. The full address shows only on your own page; a chat, a card and a `biorouter serve` page see a short hint such as "a…@example.com".

The button is not offered where it cannot work: in a browser connected to `biorouter serve`, with an external backend, or in a copy of Biorouter that has no command-line tool beside it. The row then shows the command as text. Run it in a terminal on the computer running Biorouter, then press **Check again**.

The main account has no **Sign in** or **Sign out**. Its folder is your own Claude Code or Codex setup, used outside Biorouter too, so you sign it in and out yourself, as in [Installing and signing in](coding-agents/installing-and-signing-in.md).

### What a row can warn about

| The row says | What it means | What to do |
|---|---|---|
| Same account as Claude Code. | This folder is signed in to the vendor account another folder already holds, so both draw on one plan. For Codex, that means the same ChatGPT login in the same workspace: a personal and a team workspace of one login are two accounts. | Nothing, if you meant it. Otherwise **Sign out** and sign in with the other account. |
| Signed in with an API key. | The folder holds an API key, not a plan. Claude Code and Codex accounts in Biorouter use your plan. | **Sign out**, then **Sign in** with your plan. |
| Claude Code used a different folder than Biorouter gave it. | The installed CLI ignored the account's folder, so Biorouter cannot tell which account it read. | Update the CLI, then **Check again**. |

## Signing out and removing an account

**Sign out** is in the `⋯` menu of a Claude Code or Codex account. After you confirm, Biorouter runs the vendor's own sign-out for that account's folder (`claude auth logout`, or `codex logout`). Before it runs, Biorouter checks that the installed CLI really uses that folder, so a sign-out can never reach your main account. On macOS this also removes the Keychain item that belongs to the folder, and Codex ends that folder's token. Chats on the account stop until you sign in again.

**Remove account** deletes the account. It is refused while the account is the default, worker or Crew task model; choose another one first. A Claude Code or Codex account is signed out first, then its folder, its settings and its name go. If the sign-out cannot finish (you are offline, or the vendor did not confirm it), the confirmation says so and offers **Remove anyway**. The sign-in may then keep working until it ends; you can end it from your Claude or ChatGPT account settings. Biorouter never edits the Keychain itself.

Biorouter never signs out or removes a main account, from any door.

From a chat, the `sign_out` and `remove_account` actions each wait for you on a card. In a terminal:

```bash
biorouter models profile logout claude_code@lab
biorouter models profile remove claude_code@lab            # signs out first
biorouter models profile remove claude_code@lab --anyway   # when the sign-out cannot finish
biorouter models profile list                              # names, accounts and sign-in states
```

Every command that changes an account refuses to run in a chat's shell, so a model cannot add, rename, sign out or remove an account without a card.

## Where each account's sign-in lives

Each Claude Code or Codex account has a folder of its own, named by a fixed id that never changes:

| Platform | Folder |
|---|---|
| macOS, Linux | `~/.config/biorouter/provider_profiles/native/<id>`, or `<BIOROUTER_PATH_ROOT>/config/provider_profiles/native/<id>` |
| Windows | `%LOCALAPPDATA%\UCSF\biorouter\data\provider_profiles\native\<id>` for a new account. An account made by an earlier version keeps its folder under `%APPDATA%\UCSF\biorouter\config\provider_profiles\native\<id>`. |

What the folder holds:

- **Claude Code on Linux and Windows**: its sign-in, in `.credentials.json`.
- **Claude Code on macOS**: its settings only. The sign-in is a Keychain item whose name is made from the folder's path, so each folder has its own item.
- **Codex, on every platform**: its sign-in, in `auth.json`. Biorouter asks Codex to keep it in that file rather than in the system's credential store, so each account stays in its own folder.

New Windows accounts sit in the local data folder because `%APPDATA%` roams: a sign-in copied to a second computer would break on both.

> **Note.** On macOS, moving Biorouter's data folder (for example, starting it with a different `BIOROUTER_PATH_ROOT`) signs every Claude Code account out, because the Keychain item is named after the old path. Sign each account in again. The account's help text in the app says so too.

A model turn on an account sees a copy of what the account needs and nothing of your main setup. Codex keeps each turn's working files out of the account's folder, and saves a refreshed sign-in back to the folder after the turn. That copy-back accepts only a newer sign-in of the same ChatGPT account. A chat on the account that reaches its shell could still write a broken sign-in of the same account, which would leave the account signed out until you sign in again; it could not switch the folder to another account.

## Related documentation

- [Installing and signing in](coding-agents/installing-and-signing-in.md): the main Claude Code or Codex account, and the states a row can show.
- [Compliance: vendor terms, BAA and PHI](coding-agents/compliance.md): why both coding agents are public, and how Biorouter stays within the vendors' terms.
- [The Models page](../desktop-ui/models-page.md): where accounts are listed, named and chosen.
- [Model setup](../extensions/built-in/models.md): the chat actions that add, rename, sign out and remove an account.
- [Command reference](../cli/command-reference.md): `biorouter models profile` and its verbs.
