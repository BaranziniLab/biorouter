# Connections and troubleshooting

> **What this is.** How Crew connects to your lab's workspace, how to sign in, set Crew up in your server account and change connection settings, what a deleted workspace looks like, and what each status and error message asks you to do.
> **Status:** Current. Checked against the Crew code on 2026-11-07, after the account ownership change ([design](design/account-ownership.md)) and the second part of the chat-parity build. Edited since for the account ownership follow-ups, last on 2026-11-13, without a fresh line-by-line check; its quoted strings, codes and data paths pass `node scripts/check-crew-manual.mjs` as of 2026-12-24. The parts on staying connected were checked against the code on 2026-12-24.
> **Audience:** Lab members who use Crew in the Biorouter desktop app. No SSH or terminal experience is needed.

Your lab's workspace runs on a shared lab server. Your computer reaches it over SSH, the secure login that lab servers use. The Biorouter background service on your computer keeps the connection open, connects again by itself when it is lost, and checks the server's identity.

A word in braces stands for a name that Crew fills in. For example, "Connect to {workspace}" appears as "Connect to chen-lab". {server} is the server's name in your SSH settings file (`~/.ssh/config`), or its address if that file has no entry. {server address} is always the address.

## What each status means

| Status | What it means and what to do |
|---|---|
| "Connected" | You are connected, and Crew verified the workspace. |
| "Connecting…", "Checking connection", "Updating…" or "Reconnecting…" | Wait. If the Sign in window is open, sign in. After a drop, or when Biorouter has just started, Crew [connects by itself](#automatic-reconnection). |
| "Updates unavailable" | Live updates stopped. Choose **Retry** in the connection bar. |
| **Sign-in needed** | Choose the word to [sign in](#sign-in-to-the-server). |
| "Can’t verify server" | See [Server identity checks](#server-identity-checks). |
| "Not set up on this server" | Choose **Set up Crew for my account**. See [Crew missing from your server account](#crew-missing-from-your-server-account). |
| "Not joined yet" | This computer has not joined the workspace yet. Choose **Join** if Crew shows it. On a server with an older Crew, your host has not let you in yet. See [Joining a workspace](joining-a-workspace.md). |
| "Offline" | You are not connected, and Crew is not trying. You chose **Disconnect**, or Crew [waits for you](#when-crew-waits-for-you). To connect, choose **Connect to {workspace}**. |
| "Connected" with "The workspace server has stopped saving changes. Reading still works." | The server's disk is full or failing. You can read, but posts, uploads and other changes are refused. See [A server that stopped saving](#a-server-that-stopped-saving). |
| "Deleted by host" | The host deleted the workspace. Only removing it from this computer is left. See [A deleted workspace](#a-deleted-workspace). |
| "Can’t connect" | The last attempt failed. The main area says why, such as "Crew isn’t running on {server}" or "{server} refused this computer’s SSH key". When waiting can help, Crew also [keeps trying by itself](#automatic-reconnection). See [Messages and what to do](#messages-and-what-to-do). |
| "The host deleted {workspace}." in the connection bar | The workspace no longer exists. See [A deleted workspace](#a-deleted-workspace). |

## Connect and disconnect

### Connect to a workspace

1. In Biorouter, choose **Crew** in the left sidebar. With several workspaces, choose the workspace name, then one under **Switch workspace**.
2. In the main area, choose **Connect to {workspace}**.
3. If the Sign in window opens, [sign in](#sign-in-to-the-server).

The status row shows "Connected", and your channels appear. A failed attempt adds "Tried again at {time}. {reason}." under the button. **Reconnect**, **Try again**, **Connect now** and **Connect in Crew** start the same attempt. From a terminal, see [Sign in and stay connected](command-line.md#sign-in-and-stay-connected).

### When you reopen Biorouter

On a Mac or a Linux computer, quitting Biorouter leaves the background service running and the workspace connected. When you reopen Biorouter, it connects to the service without asking you anything ([The background service](getting-started.md#the-background-service)). A pending join shows the same code, or finishes by itself.

When your computer restarts, and on Windows when you quit Biorouter, the service stops. It starts again when you open Biorouter, and after a few seconds it connects every workspace you had connected, without a click. The same happens the first time you open Biorouter after an update. If a server wants a password or a code, [sign in](#sign-in-to-the-server). A workspace you disconnected stays off, with one exception: the first start after an older version connects it too ([Disconnect from a workspace](#disconnect-from-a-workspace)). On a Mac, and on some Linux computers, unread counts and notifications start only [once you open the workspace in Crew](messages-and-files.md#unread-messages).

### Disconnect from a workspace

Choose the workspace name, then **Disconnect**. Crew does not ask you to confirm. The status changes to "Offline". The workspace stays off, also after you restart Biorouter or your computer, until you connect or sign in to it again. A pending join keeps its code.

- "Disconnected for now. Crew couldn’t save this, so it may connect again when Biorouter restarts." means that this computer could not write the change, for example because its disk is full. Free some space, then choose **Disconnect** again.
- An older Biorouter does not remember **Disconnect**. So the first time the updated service starts, it connects every workspace this computer has connected before. Disconnect the ones you do not want, once.
- If you also run an older Biorouter on this computer, what you connect and disconnect there is not remembered either.

### Connection tools in the workspace menu

The workspace menu shows who you are signed in as, such as "Signed in as @bob on lab.example.edu", once Crew has verified the connection. Before that, and while you are offline, it shows only "Server lab.example.edu". It also shows the status and the workspace fingerprint with **Copy**. When you are not connected, the last error replaces the fingerprint. Point at a line cut short to read all of it. With the keyboard, press the Up arrow from the first menu item to reach **Copy**.

**Reconnect** appears when you are not connected, and **Sign in…** only at **Sign-in needed**. **Disconnect** and **Connection settings…** are always there. An unavailable item says why: "Available after you join", "Available once the connection is verified" or "Available once you’re connected". With two or more workspaces, **Switch workspace** lists them, each with a status dot.

## Automatic reconnection

Once you connect a workspace, Crew keeps it connected until you choose **Disconnect**. After a network drop or a night with your laptop closed, the background service connects again by itself, however long that takes, and your channels come back without a click. It never asks for a password or a code, and never opens the Sign in window. To try at once, choose **Connect to {workspace}**.

It tries at once when your computer wakes up, when its network changes, when you open Crew or come back to Biorouter, and when a chat needs the workspace. Otherwise, how soon it tries again depends on what it met:

| What Crew met | When it tries again |
|---|---|
| The connection dropped, or the server cannot be reached | At once, then after 20 seconds, then 1 minute and 3 minutes later, then every 5 minutes. |
| The workspace is stopped on the server | It tries every 30 seconds for 10 minutes, then every 5 minutes. |
| The server closes the connection before you are signed in, Crew does not start in your server account, or your account already has as many connections to the workspace as it allows | After 30 seconds, then 2 minutes and 8 minutes later, then every 10 minutes for 2 hours, then every 30 minutes. Trying more often could make the server block you. |

Each wait is a little shorter or longer than that, so that a lab's computers do not all try at the same moment. These tries have no end.

At first, the main area says "Reconnecting to {workspace}" and "Crew has been reconnecting by itself since {time}. Nothing reaches the workspace until it connects. You can connect now instead.", with **Connect now**. Once the first tries have failed, the title says what is wrong, and Crew goes on:

- "Can’t reach {server}": "Crew keeps trying by itself. If your institution needs a VPN, check that it is on."
- "Can’t connect to {server}": the reason, when Crew knows it, and "Crew keeps trying by itself."

The workspace itself may be stopped on the server. A member reads "The workspace server isn’t running. Once {host} starts Crew, this computer connects by itself within a few minutes, or you can connect now."

On a Mac or a Linux computer, one sign-in serves every workspace on the same server and login: when you sign in to one, Crew connects the others over it. Windows has no such shared sign-in.

Staying connected also means that others see you online for longer, also when you are not using Crew ([What other people can see](privacy-and-security.md#what-other-people-can-see)).

### When Crew waits for you

Some things only you can do. Crew then stops its regular tries and waits for you. In some cases it still tries now and then, as the points below say. It opens no window and sends no notification. Choose **Connect to {workspace}**, or follow the screen in the main area.

- **You chose Disconnect.** The workspace stays off until you connect it again.
- **The server wants a password or a code.** Sign in. If yours asks every time, you sign in after every drop. Until you do, Crew may try again when you come back to Biorouter or change network, within the limits below.
- **The server asks you to approve each login**, for example on your phone. Crew cannot see that question, only that the server does not finish. After two tries in a row like that, at least 10 minutes apart, it waits for you. The main area then says "{server} did not finish the last sign-in. It may be waiting for your approval, so Crew waits for you to connect." Each time you connect, it may try once more after the next drop.
- **Your SSH agent asks you before each use.** Crew does not ask 1Password, Secretive, Bitwarden or gpg-agent in the background, and does not use a security key that wants a touch. On Windows, it asks only the SSH agent that comes with Windows. It connects by itself only with a key file that needs no question, or over a sign-in that is still open.
- **The server refused earlier tries, and Crew does not know what it wants now.** This happens after a restart, or when other logins on the same server used up the limit below. The main area says "Sign in to {server}" and "The server refused a sign-in earlier, so Crew waits for you." Sign in.
- **The server refused this computer's SSH key.** Here too, Crew may try again when you come back to Biorouter or change network, within the limits below.
- **Crew cannot verify the server.** The main area says "Can’t verify the connection to {server}" and "An identity check failed, so Crew waits for you. Connect to see what it found." After you connect, follow [Server identity checks](#server-identity-checks). Crew tries once more on each new network, because a hotel's sign-in page is a common cause.
- **The workspace has never connected on this computer.** Its address may be wrong, so Crew tries for an hour after you connect it, then waits for you.
- **You were removed from the workspace, or its host deleted it.** Crew does not try again.
- **The background service is stopped.** Open Biorouter. See [When you reopen Biorouter](#when-you-reopen-biorouter).

Crew limits its own tries, so that a server that refuses them does not lock your account. In 24 hours it lets a server refuse two for each login, at least 20 minutes apart, and four for all logins there together. Both counts start again when you connect or sign in without typing anything, because your key is enough or you approve the login on your phone. When a limit is reached, Crew waits for you, for that login or for every login on that server.

A chat with Crew access says "Crew is reconnecting by itself.", "Crew needs you to sign in." or "Crew is offline.", with **Connect now** or **Connect in Crew**. Both open Crew and connect. See [When Crew goes offline](agents-and-chat-access.md#when-crew-goes-offline).

## Sign in to the server

Some lab servers ask for a password, a verification code, or both. A verification code is the short code your institution's login system gives you each time. The Sign in window opens by itself when you connect and the server asks. You can also open it from **Sign-in needed**, **Sign in…** in the workspace menu, or **Sign in** in the main area.

1. In the window "Sign in to {server address}", wait for the server's question.
2. Type your password and press Enter. The characters do not appear.
3. If the server asks for a verification code, type it and press Enter.
4. If the server lists numbered options, such as "Passcode or option (1-3):", type a number and press Enter. Approve any request sent to your phone.

The window closes when the server accepts you. To stop, choose **Close**. Escape does nothing.

**Trouble signing in?** under the box has tips about your login and [jump hosts](#connection-settings).

The Sign in window asks for the server's password even when your SSH settings say `BatchMode yes`. A jump host that wants a password or a code cannot ask through it while `BatchMode yes` applies to that jump host, so ask IT to leave `BatchMode` out of its settings.

### Sign in for a chat

When a chat sets Crew up, connects or joins for you and the server asks for a password or a code, the chat shows a card, "Sign in to {login}". Choose **Sign in**, and the same Sign in window opens. What you type there goes to ssh on the server, never to the chat, the model or the chat's history. When the server accepts you, the card reads "Signed in. The chat carries on." and the chat goes on by itself. **Dismiss** ends the chat's wait with nothing signed in, and a setup that waited still waits, with **Sign in** at the top of Crew. If the server accepts you but Crew is not in your server account yet, the Sign in window says "Crew isn’t set up for your account on {server}. Biorouter can install it in your own account. It goes in ~/.local/bin and needs no administrator." Close the window, and ask the chat to set Crew up, or choose **Set up Crew for my account** in Crew.

The chat can also open the Sign in window when the server refused this computer's SSH key and the key has a passphrase that no SSH agent holds: type the passphrase there. A chat in a `biorouter serve` browser, where Crew does not work, or through ACP cannot show the card, and names `biorouter crew auth` instead ([Sign in, unlock and check a server's key](agents-and-chat-access.md#sign-in-unlock-and-check-a-servers-key)).

## Server identity checks

Every server has a host key that proves its identity. Your computer keeps the keys it trusts in its known hosts file, `~/.ssh/known_hosts`. Crew connects only to a server whose key is there, and checks that the workspace key matches your invitation. Crew adds a key only when you choose **Trust this key** for a new key you checked, never a changed one. A failed check shows "Can’t verify server" in the status row. When you connect, one of three screens says what failed.

### An unverified server

"Can’t verify {server address} yet" means the server's key is not in your known hosts file. This is normal the first time on each computer. When the key that is missing belongs to a jump host, the screen names the jump host instead, and that is the one to verify.

1. Ask your IT team for the server's fingerprint. It starts with `SHA256:`.
2. Compare it with "Fingerprint this computer read from the server" on the screen. While Crew reads it, the screen says "Reading the server’s fingerprint…". If the two match, choose **Trust this key**, and Crew connects again by itself ([Trust the key in Crew](joining-a-workspace.md#trust-the-key-in-crew)). If they differ, stop and tell IT.
3. If the screen shows no fingerprint, for example for a connection saved with a jump host, follow [Verify the server on this computer](joining-a-workspace.md#verify-the-server-on-this-computer). **How do I verify it?** offers **Open a terminal here**. If terminals are new to you, ask IT to help. Then choose **Try again**. Crew connects, and the Sign in window opens if the server asks.

A chat that meets an unverified server shows a card with the same title, "Fingerprint this computer read from the server", **Trust this key**, **How do I verify it?**, **Open a terminal here** and **Not now**. Follow the same steps. Once the key is in your known hosts file, whether you chose **Trust this key** or added it in a terminal, the chat goes on by itself, within a second or two. It looks in every known hosts file your SSH settings name for that login, so a key you keep in another file counts too.

### A changed server identity

"{server address}’s identity changed" means the server was rebuilt, or another machine is answering in its place. Treat it as a security problem until IT says otherwise.

1. Choose **Copy details for IT**, and send the details to IT. Do not connect until IT confirms the change.
2. Remove the old key, or ask IT to. In a terminal, type `ssh-keygen -R lab.example.edu` with your server's address, or `ssh-keygen -R '[lab.example.edu]:2222'` for another port.
3. Choose the workspace name, then **Reconnect**. Expect "Can’t verify {server address} yet".
4. Follow [An unverified server](#an-unverified-server) with the new fingerprint.

In a chat, the card for a changed key shows the fingerprint Crew knew and the one the server offered now, with **Copy details for IT** and nothing else. There is no **Trust this key** for a changed key, in a chat or in Crew. The chat does not wait or try again. Never let an agent remove the old key for you: in **Completely Autonomous** mode, `ssh-keygen -R` from an agent's shell asks you first ([Permission modes](../security/permission-modes.md#what-still-asks-whatever-your-mode)).

### A different workspace

"This isn’t the workspace you joined" means the server answered with a different workspace key. **Connection settings…** on that screen shows your server.

1. Choose **Copy details**. "Copied" appears beside the button.
2. Paste the details into a message to your host, and send it.
3. Wait for your host to explain what changed. If the workspace was created again, your host sends you a new invitation. Otherwise, when your host says the server is fixed, choose **Reconnect** in the workspace menu. The status row reads "Connected".

## Crew missing from your server account

"Crew isn’t set up for your account on {server address}" in the main area means your own server account has no usable `~/.local/bin/biorouter-crew`. It says "Biorouter can install it in your own account, in ~/.local/bin, with no administrator."

1. Choose **Set up Crew for my account**. Biorouter signs in to the server as you with your SSH settings, and the Sign in window opens if the server asks for a password or a code.
2. Watch the steps: "Checking server", "Signing in", "Installing Crew in your account" and "Connecting". When they finish, Crew connects, and your channels appear.

Setting Crew up here installs the program and connects, and changes nothing about [what your agent may do on the server](agents-and-chat-access.md#what-your-agent-may-do-on-the-server). After you choose Join, Crew starts this setup by itself when the program is missing, even when the server asked you to sign in first.

If it cannot work for you, **Ask your host instead** gives a ready message for your host or IT, and **Install it yourself** gives the commands ([Install Crew yourself](hosting-a-workspace.md#install-crew-yourself)). When someone else has installed it, choose **Try again**, and Crew connects.

### Setting Crew up in your server account

The same setup runs when you join, when you host (**Set up and start Crew**), when you open a workspace on a server, and from a terminal (`biorouter crew setup`, `biorouter crew host`, `biorouter crew open`). It installs Crew's server program in your own account, checks its SHA-256 on the server, replaces an older copy and keeps it as `biorouter-crew.previous`, and never replaces a newer copy with an older one. It also lists the workspaces your account has on the server, and restarts the ones you host on the new copy when nobody else is connected to them ([Keep Crew current on the server](hosting-a-workspace.md#keep-crew-current-on-the-server)). A setup a chat started appears at the top of Crew too, as "Crew is being set up on {server}.", or as "A setup on {server} is waiting for you to sign in." with **Sign in** ([Use Crew from a chat](agents-and-chat-access.md#use-crew-from-a-chat)). When setup fails, it says why, and **What the server printed** holds the server's own words for IT.

| Message starts with | What to do |
|---|---|
| "Biorouter is already setting Crew up on two servers." | Wait for one to finish, then try again. |
| "Setup stopped. Crew may be partly set up" | Try again: it finishes the setup. |
| "{server} took too long to answer" | Try again. If it repeats, check the network or ask IT. |
| "Setup waited 10 minutes for you to sign in" or "Sign-in didn’t finish, so setup stopped." | Try again when you are ready to sign in. |
| "Biorouter couldn’t read what {server} answered, so it changed nothing." | Try again. If it happens again, install Crew yourself. |
| "This Biorouter doesn’t include Crew’s server program" | Update Biorouter, or ask your host or IT to install Crew. |
| "Crew can’t run on {server}" | The server is not x86_64 Linux, or its system libraries are too old or missing. Ask IT. |
| "The copy of Crew that reached {server} didn’t match the one Biorouter sent" | Try again, and tell IT if it happens again. |
| "{server} has no tool to check the program" | Ask IT to add `sha256sum`, `shasum` or `openssl`. |
| "Your account on {server} can’t write to ~/.local/bin" | Fix the folder's permissions, or ask IT. |
| "~/.local/bin/biorouter-crew on {server} isn’t a file your account owns" | Remove it, or ask IT, then try again. Setup never replaces a link or another account's file. |
| "There isn’t enough free space in your home folder" | Free space in your home folder on the server. |
| "The connection to {server} ended before all of Crew arrived" | Try again. Nothing was installed. |
| "Another Biorouter is installing Crew in your account" | Wait a minute, then try again. |
| "Biorouter can’t tell whether Crew finished installing" | Try again to check. |
| "The Crew already in your account on {server} doesn’t work with this Biorouter." | Choose **Replace the installed Crew**. The old copy is kept beside it. |
| "Crew is installed in your account, but it didn’t start the workspace" | A host's start failed. Open **What the server printed**, which holds Crew's own message, and see [If setting up does not work](hosting-a-workspace.md#if-setting-up-does-not-work). |
| A message naming folders and `chmod go-w` | A host's folders above `~/.local/share/biorouter-crew` can be changed by other accounts. Choose **Fix it for me**, or run the command yourself ([Fix folder permissions](hosting-a-workspace.md#fix-folder-permissions)). |
| "Other people on {server} can change your home folder" | Run `chmod go-w ~` on the server, then try again. |
| "Your home folder on {server} is on network storage" or "The Linux on {server} is too old to host a workspace." | Host from another account or server. You can still join workspaces hosted elsewhere. |
| "…needs a newer Biorouter background service." | See [Replace an old background service](#replace-an-old-background-service). |
| "You already host {workspace} on {server}." | You chose a name you already host there. Choose **Open it on this computer**, or start a stopped one with the command the sentence names. To host a new workspace, choose another name. |

The code behind each message is in [Setup refusals](command-line.md#setup-refusals).

## Connection settings

Choose the workspace name, then **Connection settings…**.

| Field | What to enter |
|---|---|
| **Connection name** | The name this computer shows. |
| **Your server login** | Such as `you@server.example.edu`. Crew fills it in when you join. Change it only if IT tells you to. |
| **Privacy** | **Private** or **Public**. See [Change your connection's privacy](privacy-and-security.md#change-your-connections-privacy). |
| **Institution** | Required for Private. A short ID, such as `ucsf`. |
| **Port** | The SSH port. The default is 22. |
| **Identity file** | The full path of your SSH key, such as `/Users/you/.ssh/id_ed25519`. A path starting with `~` is refused. Leave it empty to use your SSH settings. |
| **Jump hosts** | A gateway server from IT that you pass through first. It also needs settings in your SSH settings file. See [SSH requirements](administration.md#ssh-requirements). |
| "What can your agent do on {server}?" | **Off**, **In a folder** or **As me on the server**, with the work folder and, in a folder, **Let my agent run commands in this folder**. See [What your agent may do on the server](agents-and-chat-access.md#what-your-agent-may-do-on-the-server). Full access shows its warning before you save. |

**Port** and the fields below it are under **Advanced**. A wrong value gets a note under its field. **Workspace details** copies IDs that support staff may ask for.

Choose **Save connection**. A saved change ends the Crew access of chats on that server. In such a chat, choose **Grant access again**, or start a new chat.

- A change to **Privacy**, **Institution**, **Connection name**, the agent access level or the work folder keeps the route to the server. If the workspace was connected, Crew reconnects at once.
- A change to **Your server login**, **Port**, **Identity file** or **Jump hosts** ends the connection and the sign-in that went with it. If you had the workspace connected, Crew then connects by itself with the new settings. If the server wants a password or a code, [sign in](#sign-in-to-the-server).

A value Crew refuses gets a note under its field, which opens **Advanced** if it is there. An institution that does not match the workspace's gets, for example, "This connection is for stanford, but chen-lab belongs to ucsf. Use ucsf here."

Workspaces on one server share one privacy setting and one institution. If any is Private, all stay Private.

To remove a workspace, choose **Remove {workspace} from this computer…**, then **Remove**. This disconnects it, ends every chat's access to it, and deletes this computer's key for it. Your messages stay on the server, and you stay a member, so your old invitation does not bring the workspace back. On a server with a current Crew, the confirmation asks nothing more, the host included, and says: "It disconnects, ends every chat’s access through it and deletes this computer’s key for the workspace." Its **Details** add: "Your messages stay on the server. You can open chen-lab again from any computer that signs in to lab.example.edu as @bob. Chats given Crew access through this connection can’t be given access through a new one. If this computer lost its key, choose Add this computer again instead: it keeps the connection."

- To use the workspace again, follow [Open a workspace on a server](joining-a-workspace.md#open-a-workspace-on-a-server).
- If this computer only lost its key, choose **Add this computer again** instead ([Add this computer again](joining-a-workspace.md#add-this-computer-again)).

On a server with an older Crew, a member's confirmation says to ask the host to invite you with **Add another computer for @bob**, and the host's last computer asks for the workspace's name first: read [Limits of the host role](hosting-a-workspace.md#limits-of-the-host-role) before you remove a workspace there. To delete the workspace for everyone instead, see [Delete the workspace](hosting-a-workspace.md#delete-the-workspace).

## A deleted workspace

When the host deletes a workspace, Crew on the server refuses every request for 30 seconds, then erases the workspace and stops. It leaves a small file on the server that says the workspace was deleted, so your Crew learns it whether you were using the workspace, connected but idle, or offline: from the refusal, or from that file the next time it connects. The connection bar then says "The host deleted {workspace}." with **Remove from this computer…**, the status row reads "Deleted by host", and Crew stops reconnecting to it. Nothing else is possible: there is nothing left to reconnect to.

1. Choose **Remove from this computer…**. The confirmation says "The host deleted {workspace}. Removing it here deletes this computer’s key for it and ends every chat’s access through it." Choose **Remove**. This deletes this computer's key and saved connection for the workspace.
2. Files you saved on your computer stay. Messages and files on the server are gone.

From a terminal, commands answer `The host deleted this workspace on the server. Remove it from this computer with biorouter crew connections remove.` (code `crew_workspace_deleted`), and `connections remove` removes it without the host warning, since there is no workspace left to host.

The file lasts until the server clears its temporary files, which many servers do when they restart. If you stayed offline until after that, Crew can't tell a deleted workspace from a stopped one, shows the message for a stopped workspace and keeps trying (see [Automatic reconnection](#automatic-reconnection)). Ask your host, and remove the workspace from this computer if they deleted it.

## A server that stopped saving

When the lab server's disk is full or failing, the workspace keeps running but saves no more changes. Once your Crew learns of it, when it next connects to the workspace or a change is refused, the status row still reads "Connected", and the connection bar says "The workspace server has stopped saving changes. Reading still works." Reading channels and files works. Posts, uploads and other changes are refused, and an upload that was running pauses with "The workspace server couldn’t save it". The app updates the bar when its window comes to the front, so if Biorouter stayed in front the whole time, switch to another window and back to see where the server stands now.

- If you host the workspace, the bar adds "Free space on the server, then restart Crew there." Follow [Server storage full or failing](administration.md#server-storage-full-or-failing). The workspace saves changes again only after the restart.
- Otherwise, the bar names your host, such as "Ask Alice Chen (@alice) to free space on the server and restart Crew." Nothing you do on your computer helps. Once the host restarts Crew, Crew connects again by itself, and you can resume paused uploads.

From a terminal, `biorouter crew status` and `connections show` print the same sentence, and for the host what to run on the server.

## Messages and what to do

For messages on the join screen, see [Problems while you wait](joining-a-workspace.md#problems-while-you-wait).

### Connection messages

| Message | What to do |
|---|---|
| "Can’t reach…" or "Couldn’t reach…" | Check that you are online, and on the VPN (virtual private network) if your institution requires one. Crew keeps trying by itself, and tries at once when your network changes. |
| "Crew isn’t running on {server}" | The workspace is stopped on the server, for example after the server restarted. If you host it, the screen shows the line that starts it, with **Copy**: run it on the server, as [After the server restarts](hosting-a-workspace.md#after-the-server-restarts) shows. Otherwise, the screen says "The workspace server isn’t running. Once {host} starts Crew, this computer connects by itself within a few minutes, or you can connect now." Ask your host to start Crew if they have not. Crew [keeps trying](#automatic-reconnection), so it connects within a few minutes of the start. |
| "{server} refused this computer’s SSH key" | The server offered no password or code, so the Sign in window cannot help. Check **Your server login** and **Identity file** in **Connection settings…**, and ask IT which login and key to use. If your key has a passphrase and no SSH agent holds it, a chat can open the Sign in window for you to type that passphrase ([Sign in for a chat](#sign-in-for-a-chat)). |
| "Can’t connect…", "Crew can’t connect." or "It didn’t connect" | Your server name may reach a different machine from the one that runs Crew. Ask your host. Otherwise, check **Connection settings…** with IT. |
| "…asked you to sign in" | [Sign in](#sign-in-to-the-server). |
| "Crew couldn’t verify…" | See [Server identity checks](#server-identity-checks). |
| "Crew isn’t running for you…" or "Signed in, but Crew couldn't start…" | Crew is missing from your server account. Crew sets it up by itself after you sign in, or choose **Set up Crew for my account**. See [Crew missing from your server account](#crew-missing-from-your-server-account). |
| "The host deleted {workspace}." | See [A deleted workspace](#a-deleted-workspace). |
| "Crew SSH host…", such as "Crew SSH host gateway (the jump host on this connection's route) requires StrictHostKeyChecking yes…" | Your SSH settings file lacks a setting that Crew requires for that jump host. Send the sentence to IT with a link to [SSH requirements](administration.md#ssh-requirements), then connect again. A chat is told the same sentence, with the code `crew_ssh_settings_refused`. If it adds "This computer is the workspace's server, so it needs no jump host", clear **Jump hosts** in **Connection settings…** instead ([Join from the workspace's own server](command-line.md#join-from-the-workspaces-own-server)). |
| "You already use this server for {other workspace}…" | One computer uses one institution for each server. Ask your host which is right. |
| "…dropped while it was idle." | Wait, or choose **Reconnect**. |
| "SSH bridge failed…" | The connection broke during a request, and Crew does not resend it. Choose **Reconnect**. Before you repeat your last action, check if it went through. |
| "Reconnecting to {workspace}. Nothing was sent; try again in a moment." or "Reconnecting to {workspace} in about {N} seconds. Nothing was sent. Connect now to try at once." | Crew is dialling a broken connection again, and your action was not sent. Try it again once the status reads "Connected", or choose **Connect now** in the main area to try at once. |
| "Crew couldn’t confirm whether this reached {workspace}…" | The connection broke after the request left. Check the channel before you repeat the action. |
| "…no longer a member…" or "…doesn’t recognize this computer any more…" | Your host removed you, or, on an older Crew, this computer. Ask your host. |
| "This computer no longer has its key for {workspace}." | This computer lost its key, for example after its keychain was cleared. Choose **Add this computer again** ([Add this computer again](joining-a-workspace.md#add-this-computer-again)). |
| "{workspace} no longer recognizes this computer." | The workspace dropped this computer's key, for example after you removed it in **Keys and security…** on another computer, but your account is still a member. Choose **Add this computer again** while you are still a member. The note says so too, behind the info icon beside the sentence: "Choose Add this computer again while you are still a member." |
| "You removed this computer from {workspace}." | You removed this computer in its own **Keys and security…**. Choose **Add this computer again**. |
| "Crew can't follow this account's new name, @{new}, because @{other} already uses it in {workspace}. Rename the account back to @{old} on the server and remove @{other} from {workspace} before renaming it again." | You host the workspace, and your server account was renamed to a name another member already uses. Only you can fix it, in the order the sentence gives ([Limits of the host role](hosting-a-workspace.md#limits-of-the-host-role)). |
| "Crew is being set up on {server}." or "A setup on {server} is waiting for you to sign in." | A chat or a terminal started a setup on that server. Choose **Sign in** when it waits for you, here or on the chat's own **Sign in** card, and type your password or code in the Sign in window. |
| "Setting up Crew on {server} stopped.", followed by Crew's reason | A setup a chat or a terminal started, which Crew showed here, stopped with an error. Do what the reason says, then ask the chat again, or set Crew up from Crew. **Dismiss** closes the note. |
| "{workspace}'s server runs an older Crew. Ask @{host} to update it." or "…Update it with biorouter crew setup --server {login}." | What you tried needs a current Crew on the server. Ask your host to update it, or, as the host, run that command ([Keep Crew current on the server](hosting-a-workspace.md#keep-crew-current-on-the-server)). |
| "You were removed from {workspace}. Ask a member to invite you again." | The workspace removed your account. Ask a member for a new invitation. |
| "{workspace}’s server runs an older Crew." with **Update Crew**, or with "Ask @{host} to update Crew." | The workspace runs an older Crew than your Biorouter carries (or, on a server too old to report its version, a Crew from before account ownership). The host chooses **Update Crew**, which looks for the workspaces on that server, then **Update Crew** beside the workspace ([Keep Crew current on the server](hosting-a-workspace.md#keep-crew-current-on-the-server)). If the Crew in your own account there is too old to list them, the dialog says so, with its own **Update Crew**, which updates that Crew first and then lists them. A member asks the host. × closes the note. |
| "{workspace} was removed from this computer, so it can’t be opened." | The workspace was removed here while Crew was open, for example with `biorouter crew connections remove`, and Crew opened another. To use it here again, follow [Open a workspace on a server](joining-a-workspace.md#open-a-workspace-on-a-server). |
| "Your Crew vault is locked." | Choose **Unlock**, and enter your vault passphrase. If it is refused, choose **Unlock** again. See [Use an encrypted vault](privacy-and-security.md#use-an-encrypted-vault). A chat that needs the vault shows its own **Unlock** card, which opens the same passphrase window, so the passphrase never reaches the chat. |
| "New computer on your account…" or "{count} new computers on your account." | Choose **Review**. If you did not add that computer, take its SSH access to the server away, then remove it ([Your computers](privacy-and-security.md#your-computers)). If you did, choose **Acknowledge**. |

### Live update messages

**Retry** in the connection bar checks the connection first. When live updates stop because this computer lost its key for the workspace, or the workspace no longer recognizes it, the connection bar shows the matching note from [Connection messages](#connection-messages), with **Add this computer again**, rather than one of these.

| Message | What to do |
|---|---|
| "Biorouter lost its connection to its background service, so Crew can’t reach your workspaces until Biorouter reconnects." with **Reconnect** | Biorouter reconnects by itself. If the message stays, choose **Reconnect**, the same button as the notice in the app's sidebar. Crew then loads your workspaces again. |
| "Live updates keep stopping…" or "…couldn’t confirm the request came from you." | Choose **Retry**. If it repeats, quit and reopen Biorouter. |
| "Your access to {workspace} changed." | Choose **Retry**. If it repeats, ask your host. |
| "{channel} was deleted, so it was closed." | The channel no longer exists, and nobody can bring it back. |
| "You’re no longer in {channel}, so it was closed." | Someone removed you from the channel in an open workspace. To join it again, choose **Browse channels…** in the workspace menu. |
| "{channel} is no longer available to you…" | The channel was deleted, or you were removed from it. A managed workspace does not show Crew which. Ask the channel owner if you need access again. |
| "…doesn’t recognize this computer yet." | This is normal while you wait for your host. |
| Any other message, such as "Live updates…stopped." or "Earlier messages couldn’t be loaded." | Choose **Retry**. |

### Sign in window messages

Here, **Reconnect** means: choose **Close**, then **Reconnect** in the workspace menu.

| Message | What to do |
|---|---|
| "SSH authentication ended (exit {code})…" | If you typed a password or code, it was probably wrong: choose **Close**, then **Connect to {workspace}**, and sign in again. If no question ever appeared (exit 255 is common), the server or a jump host refused this computer without asking, for example a key the server does not accept, a jump host whose key is not verified, or `BatchMode yes` on a jump host. Check the login and jump hosts in **Connection settings…** with IT. |
| "Authentication refused. Close and reconnect." | **Reconnect**. If "Crew isn’t set up" appears, see [Crew missing from your server account](#crew-missing-from-your-server-account). |
| "SSH authentication is already opening." | Choose **Close**, then open the Sign in window once. |
| "Authentication input exceeds frame limit." | Type your answer instead of pasting it. |
| "The local daemon is not available." or "Invalid daemon authentication session." | Quit and reopen Biorouter. |
| Any other message, such as "Your input couldn’t reach the server…" | **Reconnect**. If it repeats, check **Connection settings…**. |

### Other messages

| Message | What to do |
|---|---|
| "Crew needs the Biorouter desktop app" or "Crew isn't available in a browser opened with biorouter serve…" | You opened Crew in a web browser through `biorouter serve`, where Crew does not work. Open Crew in the desktop app on your own computer, or use `biorouter crew` in a terminal there. Signing in again or restarting `biorouter serve` does not help ([Getting started](getting-started.md)). |
| "Choose this private SSH connection's institution…" or "…canonical institution ID…" | Enter a short ID in lowercase letters, numbers, `-` or `_`, such as `ucsf`. |
| "This connection is for {institution}, but {workspace} belongs to {institution}…", "…is also saved on this computer for the same workspace, under institution…" or "…one computer can't mix institutions on the same server." | Use the workspace's institution in **Connection settings…**, for every workspace on that server, or ask your host. An older background service says "Crew aliases have different institutions…", and an older server "privacy_denied: connection and workspace institutions differ". |
| "Use the key file’s full path…" under **Identity file** in **Connection settings…**, or "Choose the identity file by its full path." or "Identity file must be an absolute path" when you join | Type the key file's full path, such as `/Users/you/.ssh/id_ed25519` on a Mac or `/home/you/.ssh/id_ed25519` on Linux. A path that starts with `~` is not accepted. Or leave the field empty to sign in with your own SSH settings. |
| "…needs a newer Biorouter background service…" | See [Replace an old background service](#replace-an-old-background-service). |
| "Biorouter couldn't reconnect to its background service." with **Try again** and **Quit and reopen** | The background service stopped or was replaced while Biorouter was open, for example by `biorouter crew daemon stop`, and Biorouter could not reconnect by itself. Choose **Try again**. If it repeats, choose **Quit and reopen**. Nothing you were writing is lost. |
| "This computer has no keyring service Biorouter can use…" or "This computer's keyring service isn't answering…" | This Linux computer has no working keyring. Before your first workspace, set up [an encrypted vault](privacy-and-security.md#use-an-encrypted-vault), or run `biorouter crew credentials init` ([Keep device keys in an encrypted vault](command-line.md#keep-device-keys-in-an-encrypted-vault)). A chat can set one up too: its **Set up** card opens your computer's own passphrase window ([Sign in, unlock and check a server's key](agents-and-chat-access.md#sign-in-unlock-and-check-a-servers-key)). If you already joined, start the keyring again, for example by signing in to the computer's desktop. |
| "…didn't let Biorouter use this computer's Crew keys…" | Unlock your keyring, or allow access when it asks, then try again. |
| "The workspace server can’t save messages right now…" | The server's disk is full or failing. If you host the workspace, follow [Server storage full or failing](administration.md#server-storage-full-or-failing). Otherwise, ask your host. |
| "This daemon cannot verify human Crew actions…" | See [Replace an old background service](#replace-an-old-background-service). |
| "…that Crew couldn't read…" | Choose **Retry**. If it repeats, see [Replace an old background service](#replace-an-old-background-service). |
| "Crew could not complete that action." | Try the action again. |
| "Authorize this action in the Crew panel…" | Do the action yourself in Crew, or with `biorouter crew`. |
| "…still checking this workspace’s privacy…" or "Refresh the workspace to verify connection privacy…" | Wait for "Connected", then try again. If the status is "Offline", connect first. |

### Replace an old background service

After a Biorouter update, the background service that was already running is still the old version until Biorouter replaces it. These messages mean the old service is still running:

- "This feature needs a newer Biorouter background service…"
- "Starting Crew for you needs a newer Biorouter background service…"
- "Setting Crew up needs a newer Biorouter background service…"
- "As me on the server needs a newer Biorouter background service…"
- "This daemon cannot verify human Crew actions…"

To replace the service on a Mac or Linux computer, quit Biorouter and open it again. Biorouter stops the old service and starts a new one, and the action that showed the message then works. Replacing the service stops running agent tasks and file transfers, so check them afterward.

If you use only the `biorouter` command, run `biorouter crew daemon stop`, then run your command again. It starts a new service.

On Windows, quitting Biorouter stops the service, so quit Biorouter and open it again.

## Related documentation

- [Crew user manual](README.md): every page.
- [Getting started](getting-started.md): the background service and a tour of the Crew view.
- [Joining a workspace](joining-a-workspace.md): verifying the server.
- [Hosting a workspace](hosting-a-workspace.md): restarting Crew on the server.
- [Privacy and security](privacy-and-security.md): privacy, keys and the vault.
- [Agents and chat access](agents-and-chat-access.md): chat access.
- [Command line](command-line.md): every `biorouter crew` command.
- [Administration](administration.md): installing `biorouter-crew` and SSH settings.
