# Messages and files

> **What this is.** How to write, read and copy messages in a Crew channel, how Crew keeps unsent
> drafts, how to share and list files from your computer or the lab server, and what happens to a
> deleted channel's messages and files.
> **Status:** Current. Checked against the Crew code on 2026-10-16, and its chat sections on
> 2026-11-07.
> **Audience:** Crew members who use the Biorouter desktop app.

This page assumes you have joined a workspace (see [Joining a workspace](joining-a-workspace.md)).
The message box at the bottom of a channel is one line, like a chat's: the `+` button (tooltip
"Attach") on the left, then the text, the robot icon **Ask my agent**, the microphone and the round
Send button. Longer text grows the box upward and the buttons stay on its last line.

The microphone before Send and the microphone beside **Start my agent and allow posting here**
put speech in their own text boxes for review. Their tooltip reads "Dictate. The text goes into the
box for you to check; nothing is posted until you press Send." Stopping a recording does not send
the message or start a task. A line beginning with `@agent` stays in the box until you press Enter.
Right click a microphone, or press Shift+F10 or the Menu key while it has focus, to find
**Include my private terms** when your desktop app has private dictionary access. The warning
reads "Your private dictionary terms may appear in this text, and Biorouter cannot keep them away
from public models or from other institutions' models once you paste or post it. Include them?"
Choose **Include** for one recording or **Public terms only** to record without private terms.

## Write and send a message

1. Choose the message box. It reads "Message #methods".
2. Type your message. Shift+Enter starts a new line. With a Japanese, Chinese or Korean input
   method, Enter confirms the characters and does not send.
3. Press Enter, or choose Send. Send is gray until the message has text, a finished file or a
   server path.
4. The message appears at the bottom, dimmed, with "Sending…", and turns normal once posted.
   Sending also marks the channel as read.

A message that starts with `@agent`, `/agent` or `/task` starts an agent task instead of being
posted, and the send button is named "Start agent task" (tooltip "Start your agent") while it does. See
[Start a task from the message box](agents-and-chat-access.md#start-a-task-from-the-message-box).

If sending fails, a red note above the box starts with "Couldn’t send." and gives the reason. Your
text and files stay. Fix the cause and press Send again. An unchanged message is never posted twice.
The note stays with its draft: if you move to another channel, it comes back with the draft. If the
workspace refuses a message after you moved on, the connection bar says "Couldn’t send your message
in #methods." with the reason.

| Reason                                                                                                                                | What to do                                                                                                                                                                                  |
| ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| "Messages can be up to 64 KB. Attach long text as a file."                                                                            | Shorten the message, or attach the text as a file.                                                                                                                                          |
| "Refresh the workspace to verify connection privacy before sending."                                                                  | Wait until the status row reads "Connected", then press Send again. If it shows another word, such as "Offline", see [Connections and troubleshooting](connections-and-troubleshooting.md). |
| "Nothing was sent. Check the connection, then send again."                                                                            | Crew lost the connection before the message left. Send again once the status row reads "Connected".                                                                                         |
| "The workspace server can’t save messages right now."                                                                                 | The server's disk is full or failing. Ask the host, who sees what to do in [Administration](administration.md#server-storage-full-or-failing).                                              |
| "This workspace is full…", "This workspace has grown past the size Crew supports…" or "You have used your share of this workspace's…" | The workspace reached a limit. Reading still works. Ask the host ([Workspace limits](administration.md#workspace-limits)).                                                                  |
| "…was shared in #raw-data. Share it there, or upload it again here."                                                                  | A file or server path from another channel cannot be posted here. Remove it, then upload it again or share the path again.                                                                  |
| "This channel is archived, so nothing more can be posted in it."                                                                      | Copy your text and post it elsewhere.                                                                                                                                                       |

If the connection breaks just after you press Send, Crew cannot tell at once whether the message
arrived. The note reads "Checking whether your message reached the channel…" while Crew reads the
channel again. Then it reads "Your message was sent." and the draft goes, or "Couldn’t confirm this
was sent. Check the channel, then send again." and the draft stays. A resent draft is never posted
twice.

A message holds at most 64 KB of text. Attach a long log as a file instead. Nobody can edit
or delete a posted message. There are no threads, reactions or pins. Typing `@bob` mentions Bob:
Bob sees the message marked for him and may get a notification (see
[Unread messages](#unread-messages)). Only a terminal can search a channel: see
[Post and read messages](command-line.md#post-and-read-messages).

## Format a message

Crew reads Markdown. The box shows what you type, and the formatting appears once you post.

- `**bold**`, `*italics*`, `~~struck~~`, `` `code` ``, lists, `>` quotes, `---` lines and tables
  work. `- [ ]` makes a checkbox readers cannot tick. `# Title` makes a bold line.
- Three backticks on the lines before and after a block make a code box with **Copy code**.
- Only public `http` and `https` addresses become links. They open in your browser after you
  confirm. An email address, or an address on a private network such as `localhost`,
  `10.0.0.5` or `wiki.internal`, shows as text with the address beside it, for you to copy.
- When a link's words look like an address on another site, the site it really opens follows
  them in parentheses, such as "lab.example.edu (example.net)".
- An image shows as a link such as "Image: gel". Crew never loads the picture.
- HTML shows as typed.
- A character that draws nothing or reorders the text after it, such as a zero width space or a
  direction override, shows as its code, such as `\u{202e}`. Point at it to read "Hidden
  character U+202E". **Copy text** still copies what the author typed.
- Each paragraph, list item and table cell follows the direction of its own first letters, so
  Arabic, Hebrew or Persian reads right to left.
- A mention of you, such as `@bob` when you are Bob, shows as a highlighted chip, and the message
  gets a colored mark. Your own messages never mark you, and a mention inside code or in a link's
  words does not count.

## Read a channel

- Hover over a message's time to see the full date.
- Long messages fold behind **Show more**.
- A "Restricted" marker means only private models can read that message. See
  [Privacy and security](privacy-and-security.md).
- Agent messages carry an "Agent" badge. When your chat posted one, choose the chat's title to
  open it. **Show details** opens an agent's step updates.
- Crew loads the newest 200 messages. Scroll up to the top to load 200 older ones, which appear
  above the ones you were reading without moving your place. Crew keeps up to 600 messages loaded.
- Past 600, the newest messages give way. A bar then reads "Viewing earlier messages" with
  **Jump to latest**, and **Newer messages** at the bottom of the list loads the next 200. New
  messages stay hidden until you reach the newest again.
- If others post while you are scrolled up, a button such as "3 new messages" goes to the newest
  message.

### Use the keyboard in the message list

Tab enters the list as one stop. Up and Down move between messages. Home and End go to the first
and last loaded message. Tab on a message reaches its buttons and file cards.

## Unread messages

A channel with unread messages shows its name in bold, with a count, in the Crew sidebar. The
**Crew** item in the app sidebar shows how many unread messages all your connected workspaces hold,
and on a Mac the Dock icon shows the same number. Crew checks every 10 seconds while a Biorouter
window is in front, and every 30 seconds otherwise.

On a Mac, and on a Linux computer that keeps Crew's key in its keyring, the count and the
notifications for a workspace start only once you open it in Crew. Open it once more after your
computer restarts and after you update Biorouter, because both start the background service anew.
Until then, reading the key could ask you for a password while you do something else.

While you are not looking at Crew, new messages also raise a system notification, such as "3 new
messages in chen-lab", or "Alice Chen mentioned you in #general" when one of them mentions you.
Choosing it opens Crew on that channel. A notification never shows the message's text. Crew shows
at most one a minute for each channel, and six a minute in all. Your computer's notification
settings for Biorouter decide whether they appear and make a sound.

- A channel with unread messages opens at the first of them, where a line or day band labeled
  "New" marks it. The line stays until you leave the channel or post there.
- When more is unread than Crew loaded, the channel opens at the newest message and marks nothing
  read. **Jump to first unread** loads older messages until the first unread one is in view.
- Crew marks messages read once they have been in view for one second in the active window, up to
  the newest message you have seen, never while you read older messages.
- To mark it read yourself, choose the channel name in the header, or right click the open channel
  in the sidebar (Shift+F10), then choose **Mark as read**.
- Reading a channel with `biorouter crew history` or `watch` leaves it unread. See
  [Post and read messages](command-line.md#post-and-read-messages).

## Copy a message

Point at a message, or reach it with the arrow keys and Tab, and choose the copy button (tooltip
"Copy text"). It shows "Copied". The copy holds the Markdown the author typed. If it shows
"Couldn’t copy", select the text and press Command+C (Ctrl+C on Windows and Linux). **More
actions** (⋯) holds **Copy for support**, with **Copy message ID**, which you need only when support
asks.

## Drafts you leave behind

When you switch channel, team or workspace, or leave Crew, the text in the message box is kept. It
is back when you return.

- A pencil in the sidebar marks a channel that holds a draft. While the channel also has unread
  messages, the unread count shows in the pencil's place, and the pencil comes back once you read
  them. A screen reader hears ", draft" after the channel's name either way.
- Only text is kept. An attached file waits in the **Files** tab under "Uploaded, not sent".
- Drafts are kept in memory only, so quitting Biorouter discards them.
- A draft over 1 MB is not kept. While it is that long, a note above the message box says "This
  draft is too long to keep when you switch channel. Attach it as a file."
- Crew clears a draft, and says so, when the workspace's or your connection's privacy or
  institution changes.
- When a channel that held your draft closes, because you lost access to it or it was deleted, a
  note above the message box says "#methods held your unsent draft, which can’t be sent there
  now. Copy it before you close this note." Choose **Copy draft**, then **Dismiss**. The draft is
  gone once you dismiss the note.

## Share a file from your computer

- The upload starts when you confirm the file. Others see the file only after you press Send.
- A file joins your message once its upload finishes. Text sent before then goes alone.
- Each file can be up to 1 GB. Add several files one after another.
- Crew moves two files at a time. Another upload or download waits its turn, showing "Starting…",
  until one of the two finishes.
- Crew cannot delete a finished upload, even one you remove from your message. Check the file
  first.
- An upload you cancel before it finishes leaves the part already sent on the server for up to a
  day. Until then it counts toward the workspace's file space at the file's full size.
- If you upload the wrong file, do not press Send. The copy stays on the server, where the host's
  server account and the server administrators can read it, so tell your host.

### Add a file

1. Choose the paperclip button, then **Upload a file…**. In the file window (the Finder panel on
   macOS), select one file and choose **Open**. You can also drag a file from Finder or File
   Explorer onto the channel, or paste a copied file into the box with Command+V (Ctrl+V on
   Windows and Linux).
2. After a drag or paste, a dialog asks 'Share "counts.csv" (55 KB) to Crew?'. It shows the file's
   full path and a destination such as "#methods in chen-lab". Choose **Share**. Enter or Escape
   chooses **Cancel** and shares nothing.
3. A chip with the file name appears above your text and shows the upload's progress.
4. When "Press Send to share it." appears, press Enter or choose Send. The file appears as a card
   in your message.

While a file uploads:

- A "Paused" chip has a play button. Hover over it for the reason, such as "You paused it" or
  "The connection dropped". Choose play and select the same file.
- A "Failed" chip means the workspace refused the upload, and resuming cannot fix it. Hover over
  it for the reason.
- A note under the chip says when a file with the same name or contents is already in the channel.
  If you send a corrected file under the same name, agents use yours.
- The × on an uploading chip is **Cancel upload**. Crew asks first, because the part already sent
  stays on the server for up to a day. At "Cancel uploading counts.csv?", choose **Cancel upload**,
  or **Keep uploading** (**Keep it** for a paused upload).
- The × on a finished file's chip takes the file out of your message. A file you remove, or one
  that finishes after you leave the channel, waits in the **Files** tab.
- After "The upload couldn’t start." or "The daemon refused this file selection…", check that you
  can open the file and that it is 1 GB or smaller, then try again.
- After "Your connection is now Private; this file was checked for Public. Refresh Crew and drop
  the file again.", the workspace's privacy changed after Crew checked the file. "Your
  connection's privacy changed since Crew checked it…" means the same. Choose the channel name at
  the top, then **Refresh channel**, and wait until the status row reads "Connected". Then drop
  or choose the file again, if it may still be shared under the new privacy. Do the same after a
  note that asks you to refresh the workspace.

### Files Crew will not share

A refused file shows a red note above the box. Its × closes the note.

| Refused                                                                                 | What to do                                                                                                                                                                                                                                                                                                                                                                                               |
| --------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Several files at once                                                                   | Crew takes the first, and the note names it: "Crew shares one file at a time. Only counts.csv was added." Add the others one at a time.                                                                                                                                                                                                                                                                  |
| A folder                                                                                | Zip it, or share its files one by one.                                                                                                                                                                                                                                                                                                                                                                   |
| Over 1 GB                                                                               | Share a [server path](#share-a-path-on-the-lab-server), or split the file.                                                                                                                                                                                                                                                                                                                               |
| A picture not saved as a file                                                           | Save it as a file first.                                                                                                                                                                                                                                                                                                                                                                                 |
| A shortcut to another folder                                                            | Share the original file.                                                                                                                                                                                                                                                                                                                                                                                 |
| A device, socket or pipe                                                                | Save the data to an ordinary file.                                                                                                                                                                                                                                                                                                                                                                       |
| A file that moved, changed or cannot be read                                            | Check that you can open it, then add it again.                                                                                                                                                                                                                                                                                                                                                           |
| A credential file, such as `id_rsa` or `.env`                                           | Do not share it.                                                                                                                                                                                                                                                                                                                                                                                         |
| A name with an invisible or formatting character, or with characters made to look blank | Rename the file, then share it again. Crew says so, such as "“report�.pdf” has an invisible or formatting character in its name. Rename the file, then share it again.", with each hidden character shown as �. A file you drag or paste in gets the general note "Crew couldn't take …" instead; rename it the same way. Such a name could hide the file's real type from the people you share it with. |

The credential check runs however a file arrives (the paperclip, a drag, a paste or a terminal),
and can refuse a file after you choose **Share**. It checks the file's name, and reads the file's
first and last 64 KB, so a key added to the end of a large file is caught. A credential in the
middle of a file larger than 128 KB is beyond it, so check large files yourself.
[Privacy and security](privacy-and-security.md) lists what it refuses.

## Open and save a shared file

A shared file appears as a card. When two cards share a name, each shows its post time. A name too
long for the card is cut in the middle, so its extension stays in sight, and characters that draw
nothing show as �, one for each run of them. The save window's suggested name leaves them out.
Preview shows a PNG, JPEG, GIF or WebP picture. **More actions** (⋯) holds the download controls and
**Copy for support** (**Copy file ID**, **Copy SHA-256**).

1. Choose Save (tooltip "Save counts.csv") on the card.
2. In the save window (the Finder panel on macOS), choose a folder, then **Save**.
3. If a file with that name exists, the save window asks whether to replace it. Choose **Replace**.
   Crew then asks "Replace counts.csv after the download is verified?". Choose **Replace file**, or
   **Cancel**. The old file stays until the download passes its check.
4. A bar on the card shows "Downloading 42%". When the bar goes away, the file is saved.

Crew checks each download before it saves it. If the check fails, the card gives the reason, and
**Resume…** tries again. The save window suggests a name Crew accepts. A saved file is marked as
downloaded from the internet, so macOS or Windows checks an app inside it before it opens, as for a
browser download.

If Crew refuses where you chose to save, it says what to change:

| Message                                                                                       | What to do                                                                                                                                                                                                                                                                  |
| --------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| "…starts with a dot, which Crew doesn't save into your home."                                 | Choose a name without the leading dot.                                                                                                                                                                                                                                      |
| "Choose a folder owned by your account that other accounts can't change."                     | Save into a folder of your own, such as Downloads.                                                                                                                                                                                                                          |
| "/Users/bob/shared goes through a link. Choose the folder it points to, /Volumes/lab/shared." | A folder on the way is a link, and Crew never saves through one. Choose the folder the sentence names, if it is yours, or another folder of your own. On a Mac, `/tmp` is a link to `/private/tmp`, which other accounts can change, so it gets the sentence above instead. |
| "Crew won't save into a credential or settings location. Choose another folder."              | Choose another folder.                                                                                                                                                                                                                                                      |
| "That is a folder. Give a file name…"                                                         | Choose a file name, not a folder.                                                                                                                                                                                                                                           |
| "…is a program, and Crew won't replace one. Choose another name."                             | Choose another name.                                                                                                                                                                                                                                                        |
| "A file named … already exists. Replace it, or choose another name."                          | Choose **Replace** in the save window, or another name.                                                                                                                                                                                                                     |

"You're not in that channel." means you were removed from the channel.

## The Files tab

Choose **Channel details** in the channel header, then **Files**.

| Section                         | What it lists                                                                                                |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| "In progress"                   | Unfinished transfers for this channel on this computer, with **Pause**, **Resume…** and **Remove from list** |
| "In your message, not sent yet" | Files in the message you are writing                                                                         |
| "Uploaded, not sent"            | Uploads in no message. **Attach** puts one back into your message.                                           |
| "In this channel"               | Files and server paths in loaded messages, with who shared each                                              |

Scroll up in the messages to list older files. If **Attach** says the upload no longer matches,
upload the file again. After "Message sent, but its upload record couldn’t be cleared.", use
**Remove from list** on that file.

From a terminal, `biorouter crew files list methods` lists the files shared in a channel, newest
first, each with its name, size, who shared it and when, and the attachment ID that
`files download` takes. See [Share files and server paths](command-line.md#share-files-and-server-paths).

## Pause, resume and clear transfers

A transfer is one upload or download on this computer.

- To pause, choose the pause button on the chip, or **Pause** in the card's **More actions** or on
  the "In progress" row.
- To resume, choose the play button on the chip, or **Resume…** on the card or row. Select the same
  file, or for a download the same folder and name.
- **Remove from list** deletes only this computer's record. For an unfinished download, choose the
  folder you saved into, then **Remove temporary file**. The row leaves the list. For an unfinished
  upload, the part already sent stays on the server for up to a day.
- A transfer you pause, resume or remove with `biorouter crew` or from a chat shows its new state
  here within a few seconds, or when you bring the window back to the front.

From a chat, ask "What transfers are running?", then "Pause the counts.csv upload", "Resume it from
/Users/bob/results/counts.csv" or "Remove it from the list". Each change shows a card first, naming
the transfer, its file, its size and where it goes, and runs only when you choose **Allow once**. To
resume, the chat needs the file's path on this computer: the same file for an upload, or the same
destination for a download. A chat removes a transfer only once it stopped, so it pauses one under
way first. For an unfinished download, the card names the partial file it deletes from this
computer. When the chat cannot tell where a download was saving, it says so, and you remove it in
the **Files** tab instead. A transfer's file name is workspace content, so the chat reads it only
as it reads other content ([Use Crew from a chat](agents-and-chat-access.md#use-crew-from-a-chat)).
A transfer whose file the chat may not be told of, such as a restricted one in a chat on a public
model, is listed by its state, direction and size alone, and one in a channel the chat may not
read is only counted. The chat cannot resume such an upload: it says "This chat can't resume that
upload, because it may not see which file it was sharing. Resume it in Crew, under Files."

### Transfer states

| State           | Meaning                                                                                                                                                                                                                                                                                                                                                                               | What to do                                                                                                                                                                                                                                                                                                                                                                                                               |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| "Paused"        | It stopped and can resume. The reason shows under the row: "You paused it", "The connection dropped", "The credential vault is locked", "Two other transfers were running", "The connection’s privacy changed", "The workspace server couldn’t save it" or, for any other interruption, "It stopped". After a computer restart, or quitting Biorouter on Windows, it shows no reason. | Resume it. After "The connection’s privacy changed", check the connection first, and share or save the file again if Crew refuses. After "The workspace server couldn’t save it", the server's disk is full or failing: choose **Resume…** once the host has freed space and restarted Crew. If you host the workspace, follow [Server storage full or failing](administration.md#server-storage-full-or-failing) first. |
| "Failed"        | The workspace refused it. The reason shows under the row. Resuming cannot fix it.                                                                                                                                                                                                                                                                                                     | Remove it. Upload or save again once the cause is fixed.                                                                                                                                                                                                                                                                                                                                                                 |
| "Not confirmed" | It stopped at the end, so Crew cannot tell whether it finished.                                                                                                                                                                                                                                                                                                                       | Upload or save again, then remove the old row.                                                                                                                                                                                                                                                                                                                                                                           |

A transfer waiting for one of the two under way shows "Starting…", not "Paused", and goes on by
itself. "Two other transfers were running" shows only on a transfer an earlier version of
Biorouter paused for that reason, before transfers waited their turn.

## Share a path on the lab server

For a file already on the workspace's server, such as a large dataset, share its path. Nothing is
uploaded. Readers can open the file only if their own server account may read it. Crew does not
check that it exists.

1. Choose the paperclip button, then **Share a server path…**.
2. In **Path**, type the full path, starting with `/`.
3. To name it, open **Advanced** and fill in **Label (optional)**. By default Crew uses the file
   name.
4. Choose **Add to message**, then press Send. Readers see the label, "Not uploaded" and the path
   with a **Copy** button. A reader copies the path to use the file on the server.

## Post files from a chat

An ordinary Biorouter chat can post a message with files for you, after you allow its card
([Use Crew from a chat](agents-and-chat-access.md#use-crew-from-a-chat)). Ask, for example, "Send
plot.png and counts.csv from ~/results to #methods with a note that the run finished", or "Post
/project/results/summary.csv from the server in #methods".

- One message carries up to 10 files from this computer and up to 10 paths on the server, with or
  without text. Name each file by its full path. A folder, or a file named twice, is refused before
  any card.
- One card shows the whole message: its text, each file's name, size and path on this computer,
  and each path on the server. Its first line says what it posts, such as "Post this with 2 files
  from this computer in #methods (Analysis Lab) in chen-lab on lab.example.edu as you".
- A path on the server adds "Referenced files stay on the server; members who can read them there
  open them from the post. The post is restricted, so public models never read it."
- After you choose **Allow once**, Crew uploads the files two at a time, then posts one message
  with all of them. If a file changed after the card showed it, nothing is shared or posted. If
  one upload cannot start, or stops before it finishes, the uploads still under way are paused and
  nothing is posted. The chat names the file that stopped and says where the others stand. Find
  them in the **Files** tab.
- A message with more items than that is refused with "One message carries at most 10 files. Send
  the rest in another message." (or "references" in place of "files"). Ask the chat to send the
  rest in a second message.

## Deleted channels

A channel can be deleted by its owner, or in an open workspace by any of its members, and a
team's channels go with the team ([Delete a channel](teams-channels-and-people.md#delete-a-channel)).
Crew says it "Removes #methods, its files and its messages from the workspace."

- The channel leaves everyone's sidebar. If you have it open, it closes with "#methods was
  deleted, so it was closed." In a managed workspace Crew can't tell a deleted channel from one you
  were removed from, unless its whole team was deleted, and says "#methods is no longer available
  to you, so it was closed." instead. An unsent draft there gets the note described in
  [Drafts you leave behind](#drafts-you-leave-behind).
- Its shared files are deleted from the server, and its server paths and file cards go with it.
  A file you saved on your computer stays there.
- Agent tasks and chats that read the channel lose their access.
- Its messages are no longer readable by anyone in Crew. They stay in the workspace's history file
  on the server until the host deletes the whole workspace, so the host's server account and the
  server's administrators can still read that file. Delete the workspace, or ask IT, when the
  text must be gone from the server too ([Deletion and retention](administration.md#deletion-and-retention)).

When the host deletes the workspace itself, everything it kept on the server goes, history file
included.

## Related documentation

- [Crew user manual](README.md): every page in this manual.
- [Getting started](getting-started.md): the parts of the Crew view.
- [Teams, channels and people](teams-channels-and-people.md): channels, members and archiving.
- [Agents and chat access](agents-and-chat-access.md): **Ask my agent** and shared files.
- [Privacy and security](privacy-and-security.md): "Restricted" and refused files.
- [Connections and troubleshooting](connections-and-troubleshooting.md): the status row.
- [Command line](command-line.md): every `biorouter crew` command.
- [Administration](administration.md): workspace limits.
