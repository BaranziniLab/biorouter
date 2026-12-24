# Secret guard

> **What this is.** How BioRouter keeps credential files and credential values away from the
> model: the always-on deny floor, how a tool call's arguments are resolved before they are
> judged, and the redaction of credential material in what a tool returns.
> **Status:** Current. The argument scan was rebuilt and the output redaction added on
> 2026-09-11, fixing QA-C finding H1; the sections below describe that code. Seven well-known
> password and token stores joined the floor on 2026-09-25 (Crew live QA round 4, Q4-56). On
> 2026-11-17 the symlink budget began to fail closed (SG-30) and the served page's two file routes
> began to apply the floor and the redaction (SG-27). Since #546 (1.94.6) a quoted here-document
> that only writes a file is read as data; see "Here-documents" below. On 2026-11-19 conventional
> `.env` templates were reopened, and the dispatch scan began to leave out the free text of the
> Todo tools and the source of `execute_code` (issue #522). Since 2026-11-20 a shell may not start,
> copy or link an app bundle in Biorouter's extensions folder, and a wrapper's options are read
> with their values; see "Extensions' helper apps" below. Since 2026-11-28 (OP-P0-03a) a `file:`
> URL is decoded and its links resolved before it is judged, `ps` with an environment option,
> `/proc/*/environ` and the credential store readers are refused, private reviewer and embargo
> links are refused and withheld, a recursive reader of a folder that holds a credential store is
> refused, and the output redaction reads `NAME=value` anywhere on a line; see "Readers refused
> by what they run", "Recursive readers of a store's folder" and "Output redaction" below.
> Since 2026-12-03 (OP-P0-03) the three stores on the floor that each belong to a single tool are
> declared credential rows in the marketplace's declarations, not names in the guard's code, and
> every process reads them into the floor at the guard's first use; see "Declared credential
> rows" below. In the same change each field of a word the shell splits began to be judged as a
> path, the words after a program refused by what it runs began to be read as the shell splits
> them, and a glob character in a variable's value began to count where the variable is used
> without quotes, however the assignment quoted it; see "What happens now" and "Readers refused
> by what they run". Since 2026-12-15 the dispatch scan reads the script of a custom figure drawn
> by Biorouter's own figure code (the A2UI server and the Application Drafter's `ui_figure`) as
> text, not as a shell command, and finds it with that code's own readers of the call; see "Free
> text" below. Since 2026-12-16 the text a Developer `text_editor` write puts in a file is read as
> text too, not as a path, and a data here-document stays data beside a read-only look at the files
> it wrote; see "Free text" and "Here-documents" below. Since 2026-12-18 (wave 1e) a command or
> script that captures the screen, reads which app or window is in front or fakes clicks or key
> presses is refused in every chat, whether or not Biorouter Copilot is offered; see "Screen, front
> app and fake input" below. Since 2026-12-22 the rule for the fields only a person fills in is
> described and measured here; see "Fields only a person fills in" below. Since 2026-12-23 an
> argument that holds text is known by every word of its name and read word by word as written,
> whichever tool takes it, and a refusal names the argument and the word; see "Free text" below.
> **Audience:** developers working on tool dispatch, the Developer and Biorouter Copilot
> extensions or the guardrails, and anyone reviewing what BioRouter promises about secrets.

A model with a shell can read any file the user can. The secret guard is the part of BioRouter
that refuses to let it read the few files whose whole purpose is to hold a credential — an AWS
credentials file, an SSH private key, the store BioRouter keeps provider API keys in — and, when
something gets past that refusal anyway, withholds the credential itself from the tool result.
It applies to every chat, in every permission mode, on every model: it is not a privacy-tier
feature, and a private model has no more business with the user's AWS key than a public one.

## What is protected

The floor is `DEFAULT_SECRET_PATTERNS` in
[`crates/biorouter-mcp/src/secret_guard.rs`](../../crates/biorouter-mcp/src/secret_guard.rs):
`.env`, `.env.*`, `secrets.*` (which covers `~/.config/biorouter/secrets.yaml`, the plaintext
provider-key store), `*.pem`, `id_rsa`, `id_dsa`, `id_ecdsa`, `id_ed25519`, `*.p12`, `*.pfx`,
`.aws/credentials`, `.codex/auth.json` and `.claude/.credentials.json`, at any depth.

Since 2026-12-07 it also names everything under `provider_profiles/native/`, the folders that
hold each extra Claude Code and Codex account (its sign-in, `.claude.json` with the account, and
Codex's state), and `biorouter-codex-home-*/auth.json`, a Codex turn's throwaway home, whose
`auth.json` is a hard link or a copy on Windows that link resolution cannot map back to the
account folder.

Since 2026-09-25 it also names `.netrc`, `_netrc` (its Windows name), `.pgpass`,
`.git-credentials`, `.docker/config.json`, `.kube/config` and `.config/gh/hosts.yml`. Crew's live
QA (round 4, Q4-56) shared `~/.netrc`, `~/.pgpass`, `~/.git-credentials`, `~/.docker/config.json`
and `~/.kube/config` from a renderer with a 200: none was on the floor, and what each holds — a
netrc `password` line, a pgpass `host:port:db:user:pass` row, a `https://user:token@host` URL,
docker's base64 `auth`, a lowercase kubeconfig `token:` — is a shape the output redaction below
does not recognise, so the name is the only thing that stops a read.
Their neighbours stay readable: `.git/config`, `.ssh/config`, `.docker/daemon.json`,
`.kube/cache/…` and `.config/gh/config.yml`.

Since 2026-09-29 it also names `daemon/user-action-key.json`. That file holds the key that tells
the shared background service a person is acting through the desktop app or `biorouter crew`.
It lives beside the service's `runtime.json`, at `~/.local/state/biorouter/daemon/` by default
(`$BIOROUTER_PATH_ROOT/state/daemon/` or `$XDG_STATE_HOME/biorouter/daemon/` when set). Whoever
starts the service writes it with mode 0600 in a 0700 directory, and the service removes it when
it exits. The name stops a model's casual read. The computer belongs to its user, so the design
does not try to stop an agent the user runs from acting as them. `runtime.json` is not on the floor.
Since 2026-11-28 a recursive reader of a folder above the key (`grep -r . ~/.local/state/biorouter`,
`tar cf - ~/.local/state | base64`) is refused as well (see "Recursive readers of a store's
folder"), and the output redaction recognises the key file's own record and the `key` on a line of
its own, and withholds the key. Since the second review round the floor also names the file by its
bare name, `user-action-key.json`, at any depth: a command run from the key's own folder (`env -C
DIR`, `sudo -D DIR`, `tar -C DIR`), or one that links or moves the folder first and reads the key
through the new name (`ln -s ~/.local/state/biorouter/daemon /tmp/d && base64
/tmp/d/user-action-key.json`), names the file without its `daemon/` parent. No other file has that
name. A read of the whole home folder is still not refused, and an encoded copy (`base64`, `xxd`,
`jq -r .key`) defeats the redaction; see "Known gaps".

Since 2026-11-20 it also names the cookie and password stores of Google Chrome and of the
Biorouter Browser (BB-25 in [the built-in browser](../desktop-ui/built-in-browser.md)): `Cookies`,
`Login Data`, `Login Data For Account` and `Web Data` under a `Google/Chrome/` folder (macOS
`~/Library/Application Support/Google/Chrome/`, Windows `…/Google/Chrome/User Data/`) or a
`google-chrome/` folder (Linux `~/.config/google-chrome/`), at any profile depth, and `Cookies`
under the browser's own partition, `Partitions/biorouter-embedded-browser/`. These hold a person's
signed in sessions, saved passwords and payment data, which is what the browser's Chrome import
takes care never to read (passwords) or to let leave the app (cookie values). Chrome's other
files (`Bookmarks`, `Preferences`, `Local State`) and any file merely called `Cookies` elsewhere
stay readable. Like the rest of the floor, this stops an accident, not a determined program.

From 1.94.6 and 2026-11-28 (OP-P0-03a) the floor also named three stores that each belong to a
single tool: an extension's records of the sessions it serves, an MCP server's key file and a
command line tool's token file. Since 2026-12-03 (OP-P0-03) they are declared credential rows,
not names in the guard's code; see "Declared credential rows" below.

Since 2026-11-28 (OP-P0-03a, from the skill triage's B3 idea 4) it also names
`proc/**/environ`, the environment of every running process on Linux: the background service's
secret and each extension's tokens live there. Its neighbours stay readable: `/proc/<pid>/status`
and the rest of `/proc`. Two consequences of that name: `find . -name
environ` is refused, and so is a path whose end is `environ` after an unknown part
(`cat /proc/$PID/environ`). `.netrc` and the daemon's user-action key were already on the floor;
the triage asked to confirm both, and the `h1_op_p0_03a_` tests now hold them to every spelling,
the `file:` URL included.

### Declared credential rows (OP-P0-03)

A store that belongs to one tool, rather than to the operating system or to a format many tools
share, is data, not code. It is a row in
[`landing/catalog/credentials.json`](../../landing/catalog/credentials.json), which
`landing/scripts/build-registry.mjs` copies into the `credentials` list of the declarations
channel, `landing/declarations.json` (see [the BAAM catalog](../extensions/baam-catalog.md#declarations)).
A row has an `id`, `used_by` (the catalog items that need it) and `stores` (path globs).
`check-catalog.mjs` and the app's own parser hold every row to one floor, so a store glob cannot
name a whole folder of ordinary files. The format also has a `token_commands` field; the app
parses it with its row and keeps it, and it refuses nothing.

The catalog holds the rows that were names in the guard's code until this change: an
extension's records of the sessions it serves, an MCP server's key file and a command line tool's
token file, each with the same glob the guard compiled in before. The guard's code names none of
them. Each row makes the guard refuse a read of every store it lists, so the file carries only
rows whose stores the compiled floor already refused, and a row for any other store is a new
refusal that only the owner may decide to add. The catalog check's `credentials-approved` rule
(`landing/scripts/check-catalog.mjs`) holds the file to the rows the owner approved, by a digest of
each row's `stores` and `token_commands`, and refuses an added or removed row, or a changed store or
token command, until the owner decides. A row's `id` and `used_by` refuse nothing, so renaming a row
or changing which items need it needs no decision. `secret_guard/declared.rs` builds the set in force synchronously at the guard's first use in
every process, before any scan and with no call: the rows of the `declarations.json` embedded in the
build, and the rows of the last good copy the daemon saved,
`<state>/marketplace/declarations-last-good.json`, when one is there. A CLI session, a
`biorouterd mcp` child, ACP and every test binary therefore refuse at least what the build shipped, which is
what the compiled floor refused before. When the daemon loads a newer document,
`crates/biorouter/src/marketplace_declarations.rs` calls `declare_credentials`, which only adds:
each row is read again by the guard's own parser, a row the set holds already is skipped, and the
set holds at most 4,096 rows. A row a later document drops stays in force until the process ends;
the next process starts from the newer last good copy, which does not hold it. Each addition moves
the set to a new generation, and a guard memoised for a folder (`SecretGuard::cached_for_dir`) or
the application exporter's secret floor is rebuilt at its next use. A built-in extension's
subprocess holds the embedded rows and the last good copy from its start, and a row loaded after it
started reaches it at its next start. The daemon's dispatch scan, which sees every load, stays the
authority.

Every row's sources sit beside it in
[`landing/catalog/credentials-sources.json`](../../landing/catalog/credentials-sources.json): the
project and commit read, the files or pages, the date, what they show, and what no source shows.
No script reads it.

A declared store glob is matched as the floor's patterns are: at any depth after `**/`, as spelled
and in lower case, before the file exists, and a folder that is a store is refused whole. For the
recursive readers the guard finds each declared store from its glob's literal head, below the
home folder, its `.config`, `.local/share`, `Library/Application Support`, `AppData/Roaming` and
`AppData/Local`, and `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `APPDATA` and `LOCALAPPDATA`: a plain
segment by its name in any case, a segment with a wildcard by listing the folder (at most 256
entries), and a `**` ends the walk, since the folder it starts in is the store.

Where the known end of a path is compared with the end of each floor pattern (`find -name`, and a
path behind an unknown folder; see the section on a floor entry's last name below), a declared
folder store's last `**` never stands for the whole known end on its own. A single name meets only
that wildcard, so it could be any file in any folder, and `find ~/.local/state -name runtime.json`
runs as on `main`, whose floor holds no pattern that ends that way. A known end that also names the
folder (`<folder>/runtime.json` after an unknown `cd`) is still compared, and a direct read below
the folder is refused by the glob itself.

### The Chrome key helper (BB-23)

One command is refused by what it runs rather than by a path: `biorouterd browser-key`, the
hidden helper that reads the key Chrome encrypts its cookies with, for the desktop app's
**Import from Chrome**. On macOS a person who once answers the Keychain prompt with **Always
Allow** has allowed `biorouterd` to read that key silently from then on, and an agent's shell
runs `biorouterd` as the same person. So the command scan refuses any command that names the
helper, in every spelling the resolver can read: a path or another case (`BIOROUTERD`, `.exe`),
quotes and backslashes, `env` and the other wrappers, variables and earlier assignments, `sh -c`,
`eval`, here-documents, an `alias` body, a command substitution, and a list or string handed to
`subprocess` or `system`. It judges words, not paths: the subcommand `browser-key` together with
either the program `biorouterd` or the `--source` option the helper cannot run without, anywhere
in one tool call, so a renamed copy (`/tmp/x browser-key --source chrome`) is refused too, while
`rg browser-key` (searching this code) is not. The refusal tells the model to ask the person to
import from Chrome themselves (`HelperSighting` in `secret_guard/resolve.rs`).

This is the first of two layers. A static scan cannot see a command assembled at run time
(`printf` pieces, base64), so the helper itself also refuses any caller but the desktop app's
main process, and answers that one only masked with a one-time request on its standard input
(`crates/biorouter/src/browser_key.rs`; [the built-in browser](../desktop-ui/built-in-browser.md),
"The macOS Keychain prompt (BB-23)").

### Readers refused by what they run

Since 2026-11-28 (OP-P0-03a, AR-11 in the platform review) the command scan also refuses two
families of program by what they print rather than by a path (`Resolver::refuse_secret_reader` in
`secret_guard/resolve.rs`). The program is read behind the same wrappers as above, and every word
with its variables expanded, so `F=eww; ps $F` is refused. The wrapper table also knows `setsid`,
`flock` (its `-c` command line included), `ionice`, `chrt`, `taskset`, `unshare`, `systemd-run`,
`nsenter`, `script` (util-linux `-c` and the BSD `script FILE COMMAND`), `watch` (whose words are
also run as one `sh -c` line, so `watch 'ps eww'` is read), the multiplexers `busybox` and
`toybox`, and, since the second review round, macOS's `arch` (`-arm64`, `-x86_64`, `-arch NAME`)
and `xcrun` (`-sdk NAME`), `sandbox-exec`, `pkexec`, `chroot`, `strace`, `firejail`,
`proxychains`, `torsocks`, `fakeroot`, `screen`, `parallel` (whose `:::` arguments are the
program's words), `uvx`, and the subcommands `launchctl asuser UID`, `launchctl bsexec PID`,
`pipx run`, `uv run` and `uv tool run`.

The commands a runner starts are read the same way (`Resolver::runner_children`): the one
`xargs`, `find -exec` (and `-execdir`, `-ok`, `-okdir`), `fd -x` and `-X`, `gdb --args`,
`lldb --` and `runuser -u USER` run. What the runner supplies itself (`xargs`'s input, `{}`) is a
value that cannot be known, so a credential store reader whose subcommand comes from it is refused
(`echo dump-keychain | xargs security`, `xargs -I{} security {}`), and so is `xargs ps` with no
word of its own. The `-c` command line of `su`, `runuser` and `ksu`, the command `ssh` runs on
this machine (`localhost`, `127.*`, `::1`), the shell command of a `tmux` subcommand that runs one
(`new-session`, `split-window`, `run-shell`, …), the action of `trap` and the body of `alias` are
each read as a script.

A program word read through a variable or a glob is read as each program it may be, split into
words as the shell splits an unquoted value (`Resolver::program_lines`): `GREP=grep; $GREP -r …`,
`X='ps eww'; $X`, and `/bin/?s eww` or `/usr/bin/secur* dump-keychain`, whose glob could name
`ps` or `security` (the names it is matched against are `KNOWN_PROGRAMS`). A command substitution
in an assignment is walked as the command it is, as one after a command word always was:
`KEY=$(security find-generic-password -w …)`, `OPENAI_API_KEY=$(…) python3 run.py` and
`x=${Y:-$(ps eww)}`. The words after `sh -c SCRIPT` are the script's `$0`, `$1`, …, and
`set -- …` sets them, so `sh -c 'ps "$1"' _ eww` and `set -- eww; ps "$1"` are read as `ps eww`.
What `echo`, `printf` or `print` prints is read as a script when a shell runs it, through process
substitution (`bash <(echo 'ps eww')`, `source <(…)`, `. <(…)`) or a pipe into a shell that reads
its script from it (`echo 'ps eww' | sh`, `printf '…\n' | bash`). A here-string is a script to a
shell or `source`, as a here-document's body is, so `bash <<< 'ps eww'` is refused; to any other
program it is data, so `tr a-z A-Z <<< 'security find-generic-password'` is not.

A word whose value cannot be known (`ps "$(…)"`) is not refused, as everywhere else in the scan;
what such a command prints still passes the output redaction, which reads a `ps eww` listing
(below).

- **`ps` with an environment option.** The background service's secret and every extension's
  tokens sit in those processes' environments. `ps` prints them for the letter `e` in an option
  word with no dash (`ps e`, `ps eww`, `ps auxe`, on Linux and macOS alike), for the letter `E` in
  such a word on macOS (`ps axwwE`, `ps Eax`), and for macOS's `-E`. A value an option takes is
  skipped (`ps -o user`, `ps -u eve`). A word only partly known is judged by the letters that are
  known: `ps eww"$X"` and `ps "$X"eww` are refused for their `e`. `ps -e`, which selects every process on macOS and Linux
  and prints no environment, stays allowed, as do `ps aux`, `ps -ef` and `ps -A`. The Linux file
  that holds the same text, `/proc/<pid>/environ`, is on the floor. A bare word after an option
  the table does not know to take a value is read as option letters, so `ps -C electron` (procps'
  command-name option) is refused for its `e`, while `pgrep -l electron` lists the same
  processes.
- **The operating system's credential store.** macOS `security` with a subcommand that prints or
  exports a secret or opens one to other programs (`find-generic-password`,
  `find-internet-password`, `find-key`, `dump-keychain`, `export`, `export-smartcard` and the three
  `set-*-partition-list`), matched as a prefix because `security` runs the first subcommand a
  prefix names (`security find-g` is `find-generic-password`), and its interactive `-i` and `-p`;
  the Secret Service's `secret-tool` with anything but `store`, `clear`, `lock` and its help;
  `kwallet-query` and `kwalletcli` with anything but their help, and `lssecret` with any option
  (`-s` prints the secrets); `qdbus`, `dbus-send`, `gdbus` and
  `busctl` naming KWallet, the Secret Service or the GNOME keyring; and Python's `keyring get`,
  as a command or as `python -m keyring`. Biorouter's own provider keys are in that store.
  `security list-keychains`, `find-certificate` and `find-identity` stay allowed.

Since 2026-12-03 (OP-P0-03) the words after the program are read as the shell will pass them
(`Resolver::argument_lines`): first as written, each word one argument, as before, and then, for
a variable or a command substitution outside double quotes, as the fields it splits into at
blanks and at each value the command or the environment gives `IFS` that the guard knows. So
`A='-p 1 eww'; ps $A`, `A='find-generic-password -w -s demo'; security $A` and
`A='get demo-service someone'; keyring $A` are refused, as `ps -p 1 eww`, `security
find-generic-password …` and `keyring get …` are, while `F=aux; ps $F` is not. A brace expansion is
also read as one word per alternative, in order, and `"$@"` and an expansion the guard does not
emulate (`"${A[@]}"`) count as words the shell splits even in quotes. Only what an expansion
produced is cut, as in the shell: a blank or an `IFS` character the command wrote in quotes never
splits the word, and a word that writes an `IFS` character without quotes is not cut at that
value, so `B=; keyring "get x"$B` stays allowed. An `IFS` value the guard cannot know adds no
reading of its own, so such a word is read whole and at blanks, never refused as too complex.

The refusal says what the command would have printed and tells the model to ask the person for a
credential it needs.

Code an interpreter runs from its command line is read the same way a here-document's body is:
each quoted string in `python -c`, `ruby -e`, `perl -e`, `node -e`, `Rscript -e`, `php -r`,
`lua -e`, `julia -e` and `deno eval` is judged as a path, so `python3 -c "open('notes.txt')"` is
refused when `notes.txt` is a link to `.netrc`, and so is `python3 -c "open('.netrc')"` run in the
home folder. A string that only names a protected file (`print('.env')`) is refused too.

### Recursive readers of a store's folder

Since 2026-11-28 (OP-P0-03a review) a command that reads, copies or archives every file in a
folder is refused when that folder holds a credential store that exists now
(`Resolver::refuse_store_folder_read`): `grep -r` and `-R` (and `-d recurse`), `rg`, `rga`, `ag`,
`ack`, `ugrep`, `sift` and `pt`, `find` with `-exec`, `-execdir`, `-ok` or `-okdir`, `fd` with
`-x` or `-X`, `cp -r`, `-R` or `-a`, `ditto`, `rsync -r` or `-a`, `scp -r`, `tar` and `jar` that
create, append or update, `zip -r`, `7z a`, `pax -w`, `xar -c`, `hdiutil create -srcfolder` and
`rclone copy`, `sync`, `move` and `cat`. A long option is matched by any abbreviation of two or
more letters, as `getopt_long` takes one (`grep --rec`, `cp --arch`, `tar --cre`, `zip
--recurse-p`). The rule is applied to the program behind the wrappers, to the one a runner starts
(`xargs grep -r …`, `find … -exec tar cf - ~/.ssh \;`, `arch -arm64 tar …`) and to a program
named by a variable or a glob, as above. A search with no folder named reads the one it runs in.
In `tar`, `-C DIR` sets the directory for later members, and each relative `-C` starts from
the preceding directory. In `jar`, each `-C DIR` starts from the invocation's working
directory and applies to the following member. The guard checks each member from its
effective directory and keeps the directory changes local to that archive invocation.
`find`'s action is kept off a store only by `-name` or `-iname` tests before it that no component
from the start point's own name down to the store can match, with no `-o`, `!`, `-not` or `,` that
could make them optional: `find ~/.local/state -name runtime.json -exec cat {} +` is allowed, while
`-name '*.yaml'` over `~/.config` (which reaches `secrets.yaml`), `-name biorouter` (a folder on
the way to the key), a name test after the action, and any path, regex or link test (`-path
'*daemon*'`, `-regex '.*'`, `-lname`) do not keep it off. The stores are the
floor's files that sit in a folder of their own: `.aws/credentials`, the SSH private keys,
`.kube/config`, `.docker/config.json`, `.config/gh/hosts.yml`, `.codex/auth.json`,
`.claude/.credentials.json`, Biorouter's `secrets.yaml` and the shared daemon's user-action key,
wherever `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `BIOROUTER_PATH_ROOT` and `APPDATA` put them, the
`provider_profiles/native` folder as a whole under the home folder's `.config/biorouter`,
`XDG_CONFIG_HOME`, `BIOROUTER_PATH_ROOT`, `APPDATA` and `LOCALAPPDATA` (where new Windows accounts
live), each Codex throwaway home under `TMPDIR`, `TEMP` or `TMP` (at most 256 entries listed), and
since 2026-12-03 (OP-P0-03) every store of the declared credential rows, found from each glob's
literal head as "Declared credential rows" describes (the MCP server key file this list named
before is one of them). A store whose name varies (a glob segment with a wildcard) is found by
listing its folder, at most 256 entries. So `cp -r ~/.aws /tmp/x`, `tar cf - ~/.ssh | base64`,
`grep -r . ~/.local/state/biorouter` and `find ~/.local/state -type f -exec base64 {} +` are
refused, and so is a recursive read of a folder that holds a declared store, while `grep -r
TODO .` in a project, `ls -R ~/.local/state` and `find ~/.local/state -name
runtime.json` are not. A folder is compared as written and with its links resolved. A copy's
destination is not a folder it reads. The home folder itself and the folders above it are not
refused this way: they hold the person's whole work, and refusing every recursive search of them
would refuse ordinary tasks (see "Known gaps").

### Private reviewer and embargo links

Since 2026-11-28 (B3 idea 4) a tool call whose arguments hold a private reviewer or embargo link
is refused, under any key, prose included: a GEO reviewer token (`ncbi.nlm.nih.gov/geo/…?token=`),
a Zenodo share or preview link (`zenodo.org/…?token=`), a Figshare private link
(`figshare.com/s/…`, and its download form `figshare.com/ndownloader/files/…?private_link=` on any
`figshare.com` host), a Dryad review link (`datadryad.org/stash/share/…`) and an OSF view-only link
(`osf.io/…?view_only=`). Each opens unpublished data to whoever holds it, so the agent may not
fetch, test or copy one; the refusal masks the token and asks for a placeholder such as
`[private reviewer link]`. The same services' public links stay allowed. A link is also read with
its slashes JSON-escaped (`\/`) or percent-encoded (`%2F`, a link inside another URL), and with
its `?`, `&` and `=` written `&amp;`, `%3F`, `%26` or `%3D`. The patterns are
`REVIEW_LINK_PATTERNS` in `secret_guard.rs`, which the output redaction reads too.

### `file:` URLs

On Windows, the scanner keeps the server and share in both `file://server/share/…` and
`file:////server/share/…`. It recognizes a verbatim drive or UNC share before looking for a
query. It checks the resulting path under the same lexical and filesystem rules as the ordinary
spelling and refuses a UNC share or namespace whose root it cannot identify.

A tool that takes a `file:` URL (MarkItDown's converter, a fetcher, `curl`) decodes it before it
opens the file, so the scan does too, under any key and in a command, a code literal or prose
(`file_url_templates` in `secret_guard/resolve.rs`): `file:///…`, `file://localhost/…`, a nonlocal host (dropped on Unix),
the single-slash `file:/…`, a scheme in any case, the query and fragment cut off, and
percent-encoding decoded, `%2F` included. `curl` first expands its own URL globs, whatever the
shell quoted, so the scan does that too (`curl_globs`): a set (`{.netrc}`, `.net{r}c`,
`{x,.netrc}`), a range (`[0-9]`, `[a-z]`, `[01-10:2]`), and a bracket that is no range curl knows
read as each character it holds (`[.]netrc`). The original spelling is judged as well, and past 64
readings a set or range becomes a part that cannot be known, which is still judged: a range with
more values than that (`[0-70]`, `[1-99]`) is such a part, never the characters it is written
with. The decoded
path is then judged like any other, links resolved, so `file:///…/%2Enetrc`,
`file:///…/.kube/%63onfig`, `file:///…/{.aws}/credentials` and a `file:` URL naming a link to
`.netrc` are refused. Until 2026-11-28 the scan read such a URL as a relative name that matched
nothing and never resolved its links, and MarkItDown read the file (B3 defect 7).

### Extensions' helper apps

A second command is refused by what it starts. An extension installed into Biorouter's
extensions folder may ship a helper app that the person granted macOS Accessibility and Screen
Recording, and an agent's shell runs as that person, so a shell that started the helper would
look at and control the desktop with none of the extension's own consent. The command scan
therefore refuses a command that starts an app bundle (a folder whose name ends in `.app`) inside
that folder:

- the command's program is a path inside such a bundle: the real program behind `sudo`, `env`,
  `nice`, `timeout`, `exec`, `nohup` and the other wrappers, a program in the command line
  `env -S` splits, or the one `xargs`, `arch` or `find -exec` runs. Each wrapper's options are
  read as its `getopt` reads them (`wrapper_spec` in `secret_guard/resolve.rs`), so an option's
  value (`nice -n 10`, `sudo -u root`, `env -u FOO`, `timeout -s KILL 5`) is never taken for the
  program. When a wrapper's option is one its table does not know, the word after a bare name is
  read as the program too, since the option may have taken that name as its value;
- `open` starts something in such a bundle: the app `-a` names by path or name, or `-b` by bundle
  identifier, or an operand (a path, or a `file:` URL, also as `-u`'s value) that is an app
  bundle, the extension's own or one nested in it, or a file in one that can run, which Terminal
  would run. A folder in a bundle opens in the Finder and any other file in it opens in the app
  that reads it, so those stay allowed, as does every operand of `open -R` (reveal in the
  Finder), `-e` and `-t` (open in a text editor);
- `osascript -e` names it as an application (`application "Name"`, `application id "id"`,
  JavaScript's `Application("Name")`);
- `cp`, `mv`, `ln`, `link`, `ditto`, `rsync` or `install` copies, moves or links it: a source is
  such a bundle, a folder or a file that can run inside one, or a folder in the extensions folder
  that holds one. macOS keys the grants to the app's code signature, not its path, so a copy keeps
  them, and a link starts the bundle itself. The start rule cannot follow either, because the copy
  or the link does not exist yet while the command is read. Copying a file in a bundle that cannot
  run (its `Info.plist`, a resource) is reading, and a destination is never judged, so copying
  into the folder stays allowed.

The folder is `<config>/extensions` as Biorouter resolves it, `$BIOROUTER_PATH_ROOT/config/extensions`
when that is set, together with the platform folder (`~/.config/biorouter/extensions` on macOS
and Linux), which a run under a path root can still reach. A path is resolved as every other word
is (`~`, variables and earlier assignments, globs, `cd`, links, `sh -c`) and compared without
regard to case. A name or identifier is matched against the bundles found in the folder: each
bundle's file name and the `CFBundleName`, `CFBundleDisplayName`, `CFBundleExecutable` and
`CFBundleIdentifier` its `Info.plist` gives (`Resolver::refuse_extension_app` in
`secret_guard/resolve.rs`, `SecretGuard::extension_bundle_of` in `secret_guard.rs`).

The rule names no extension: it is about the folder, so it holds for any extension that brings a
helper app. It is separate from Biorouter Copilot's own rule for its engine (AD-12 in
[the Copilot design](../design/copilot-agent-desktop.md)), which it does not change. Reading,
listing and inspecting the folder stay allowed (`ls`, `cat`, `find`, `du`, `plutil -p`,
`codesign -dv`, `open` on the folder itself, `open -R` on a bundle, `open -a TextEdit` on its
`Info.plist`, copying that file out), with or without a wrapper in front (`sudo -u root cat …`),
as does starting an app that is not in it. The refusal tells the model to use the extension's own
tools.

The floor is not only the agent's. Crew's local file registration
([`crates/biorouter-server/src/crew/local_files.rs`](../../crates/biorouter-server/src/crew/local_files.rs))
refuses an upload source or a download destination the floor names (Q3-01), consulting only the
machine-wide statements: the floor and the global `.biorouterignore`.

A `.biorouterignore` adds patterns: the project's own file for paths inside the project, and the
global `<config>/.biorouterignore` for every path. Either can reopen one specific file with a
gitignore negation (`!path`), because user patterns are layered after the floor. A pattern with a
slash is anchored, so reopening a store at any depth takes `**/`: `!**/.kube/config` in the global
file reopens every kubeconfig, for the agent and for Crew, and leaves the rest of the floor
standing (`q4_56_a_negation_reopens_one_store`).

Under `BIOROUTER_PATH_ROOT` there are two global files, layered in this order: the root's own `config/.biorouterignore`, which the workspace map reads too, then the person's platform file, so a run under a root adds its own rules and never drops the person's (`global_ignore_files`, `crates/biorouter-mcp/src/secret_guard.rs:1629`). With no root, or a blank one, there is one global file, as before.

### Screen, front app and fake input

A third kind of command is refused by what it does to the desktop (wave 1e, 2026-12-18). In
every chat, whatever its tier, approval mode or extensions, and whether or not Biorouter Copilot
is offered or granted there, a shell command or a script the shell runs is refused when it
captures the screen, reads which app or window is in front or lists other apps' windows, or fakes
clicks or key presses. A chat with no desktop tool once named the front app through `osascript`
in the shell, and no card asked the person first; a sentence in the prompt asks the model not to
try (see [Biorouter Copilot](../extensions/built-in/computer-controller.md#the-shell-rule-without-copilot)),
and this rule is the floor under it. The rule is one module of tables and pure string functions,
[`secret_guard/desktop.rs`](../../crates/biorouter-mcp/src/secret_guard/desktop.rs), and the
resolver applies it wherever it already reads a command (`Reason::Desktop`,
`crates/biorouter-mcp/src/secret_guard/resolve.rs:192`). It is the same on macOS, Linux and
Windows: every host reads every table, so `xdotool` is refused on a Mac too. Code handed to any
tool is judged as code whatever the argument is called: a value under `source`, `applescript`
or `payload` that reads as code is judged by what it does, not passed over for its name, while
text a tool writes or types is left alone.

Two rules decide it:

- **The program** (Rule P, `program_controls_desktop`, `desktop.rs:311`). A program that does
  nothing else (`PROGRAMS`, `desktop.rs:46`) is refused whatever its arguments, unless every
  argument asks for help or the version: `screencapture`, `cliclick`, `lsappinfo` and `peekaboo`
  on macOS; `xdotool`, `xte`, `xvkbd`, `wmctrl`, `xwininfo`, `xprop`, `xlsclients`, `xwd`,
  `scrot`, `maim`, `gnome-screenshot`, `spectacle`, `flameshot`, `ksnip`, `xfce4-screenshooter`
  and `mate-screenshot` on X11; `ydotool`, `ydotoold`, `wtype`, `dotool`, `dotoolc`, `kdotool`,
  `grim`, `grimshot`, `hyprshot`, `wayshot`, `wf-recorder` and `wl-screenrec` on Wayland;
  `nircmd`, `nircmdc`, AutoHotkey and AutoIt (and an `.ahk` or `.au3` script started by name) on
  Windows; `mss` anywhere; and a program named for a desktop library (`uvx pyautogui`,
  `pipx run pyautogui`, `uv tool run pyautogui`, which run the library's own command). A few
  programs are refused only for some arguments (`BY_ARGUMENTS`, `desktop.rs:97`): ImageMagick's
  `import` with `-window`, `-screen` or an image to write (also as `magick import` and
  `gm import`), `ffmpeg` and GStreamer with a screen capture device (`x11grab`, `gdigrab`,
  `avfoundation`, `ximagesrc`, `pipewiresrc` and the like), `tasklist /v`, a D-Bus call
  (`qdbus`, `gdbus`, `dbus-send`, `busctl`) naming a screenshot, a screencast, remote desktop or
  the active window, `hyprctl activewindow`, `clients` or `dispatch`, and `swaymsg -t get_tree` or
  `seat`. The program is found the way the secret readers find theirs (`refuse_reading`,
  `resolve.rs:1221`, which asks `refuse_desktop_at`, `resolve.rs:1273`): behind wrappers, through
  variables and globs, in `sh -c` and `eval`, in a here-document a shell runs, and in what
  `xargs` and `find -exec` start. The command line a launcher starts is read too (`cmd /c`,
  `start`, `Start-Process`; `launched`, `desktop.rs:358`).
- **The code** (Rule C, `code_controls_desktop`, `desktop.rs:613`). Code text is refused when it:
  - names an interface that does those things (`CODE_API`, `desktop.rs:437`): `"System Events"`
    as a quoted app name, `path to frontmost application`, `CGWindowList…`, `CGEventPost`,
    `AXUIElement`, ScreenCaptureKit, `pyautogui`, `pynput`, `ImageGrab`, `robotjs`,
    `java.awt.Robot`, `CopyFromScreen`, `SendKeys`, `GetForegroundWindow`, `MainWindowTitle`,
    `_NET_ACTIVE_WINDOW`, the desktop portals, GNOME Shell's screenshot and the like;
  - imports `mss`, `keyboard` or `mouse` in a Python import statement that starts a line or
    follows `;`, a quote or a backquote (`CODE_IMPORT`, `desktop.rs:466`):
    `from keyboard import send`, `import os, mss`, `echo 'import mss' > x.py`. Prose such as
    "counts from mouse cortex" in a comment, a string or a plot title is not one;
  - starts a program Rule P refuses whatever its arguments (not `mss`) where a command starts: at
    the start of a line, a quoted string or a backquote, or after `;`, `&`, `|`, `(`, `$(` or a
    word such as `then`, `sudo` or `xargs` (`PROGRAM_START`, `desktop.rs:482`). The name counts
    written in lower case, as a command is, or in any case with `.exe`:
    `subprocess.run(["xdotool", …])`, `os.system('scrot s.png')`, `"NirCmd.exe"`.

  An interface's own name (`pyautogui`, `CGWindowListCopyWindowInfo`) is read anywhere in code,
  because prose does not use it; words prose does use are read only in those code shapes, so
  "System events per hour", "the frontmost window" and `print('Grim reading')` are not refused.
  Code text is read in:
  - an interpreter's inline code (`python3 -c`, `node -e`; `interpreter_code`,
    `resolve.rs:5440`), every word after `osascript`, `osacompile`, `swift`, `pwsh`,
    `powershell`, `cscript` or `wscript` (`JUDGE_ARGUMENTS`, `desktop.rs:167`), and
    `python -m MODULE`, read as `import MODULE` (`resolve.rs:1321`);
  - every here-document body that is not data (`resolve.rs:848`), and a here-string or printed
    text (`echo`, `printf`, `print`) that a program reading code takes: `python3 <<< …`,
    `echo … | osascript` (`resolve.rs:695`, `resolve.rs:822`);
  - a command line that looks like PowerShell, which the Windows Developer shell runs
    (`looks_like_powershell`, `desktop.rs:1163`, asked at `resolve.rs:582`);
  - a tool argument whose name ends in the word `code` or `script` (`is_code_key`,
    `desktop.rs:1176`, asked by the dispatch scan at `crates/biorouter-mcp/src/secret_guard.rs:1006`):
    `code`, `python_code`, `script`, `apple_script`, `appleScript`, so Compute's `code` and a
    third party's AppleScript or Python tool, but not `transcript` or `barcode`. Biorouter's own
    figure scripts are read as text, see "Free text";
  - a tool argument under any other name (`source`, `applescript`, `python`, `code_snippet`,
    `payload`, `pre`, at any depth inside objects and arrays), judged by what it says
    (`read_value`, `desktop.rs:1090`, asked through `scan_desktop_value`, `resolve.rs:1426`, at
    `secret_guard.rs:1011`). Its lines are read in order, blank lines and comments skipped. A `#!`
    first line decides: a shell's makes the text a shell script, any other interpreter's makes it
    code. Otherwise a line that starts a statement makes it code (`CODE_START`, `desktop.rs:702`:
    a whole import such as `import pyautogui`, `import os, mss`, `import java.awt.Robot;` or
    `import x from "y"`, `require(`, a declaration, a typed one ending as a statement does such
    as `Robot r = new Robot();`, one after a modifier ending in `{`, `;` or `=>` such as
    `public static void main(…) {`, an assignment such as `x=1`,
    `$x=1` or `x <- 1`, a call, a method called with no parenthesis such as
    `Process.spawn "…"`, a block such as `try:`, `for _ in x:` or `if (x) {`, `return x`,
    `await f()`, `print "x"`, a decorator, a notebook's `%` and `!` lines, VBScript's own starts,
    AppleScript's own starts, `tell application "…"`, `do shell script`, `set x to …`,
    `display dialog "…"` and `use framework "…"` capitalized too where the line has the script's
    shape, as AppleScript ignores case (`Tell application "System Events" to …`,
    `DO SHELL SCRIPT "…"`, `Set x to (…)`), a PowerShell line), and a line that starts a shell
    script's line makes it a shell script (`SHELL_START`, `desktop.rs:1022`: `set -e`, a builtin
    with a shell's argument such as `cd src`, `echo "$x"`, `export X=1` or `source ./env.sh`,
    `if [`, a loop with `; do`, `X=1 cmd`, `@echo off`, a program that reads code handed its code
    inline such as `osascript -e '…'`, `python3 -c "…"` or `pwsh -Command "…"`; or a line in
    lower case that does not read as code and joins commands with `&&` or `||`, redirects errors
    with `2>&1`, substitutes a command with `$(`, or takes an option and then a `; ` or a
    redirect, `SHELL_JOINS`, `desktop.rs:1041`). "cd into the repo", a table row and "run it;
    xdotool failed" are none of these, nor is a line whose first call goes on as a sentence
    ("pyautogui.click(100, 100) not working on macOS", "x = f() returned None; why?",
    "import pyautogui fails") or opens a call the text never closes ("pyautogui.click(" as a
    search; `sentence_after_call`, `desktop.rs:802`), nor "Tell application owners" or "Set this
    to true". A comment after a call is not a sentence (`#`, `//`, `/*`, `(*`, `<#`, and `--` on
    its own, as Lua, SQL and AppleScript write one). A line that is neither is passed over, a lone word such as "Note" too. Text whose
    first line that decides anything is a sentence, a list item, a quote, a fence or a table row
    (`PROSE_START`, `desktop.rs:1052`) is not judged at all, whatever it names further on, so
    "Take a screenshot", "I tried screencapture -x", "Here is the fix:" followed by code, and
    "use pyautogui or pynput" pass.
    - Code is read for an interface or an import as above, and for a program only where code
      starts one (`code_value_controls_desktop`, `desktop.rs:621`): inside a call that runs a
      program, its string in any prefix or a triple quote (`subprocess.run(['screencapture', …])`,
      `os.system(r'xdotool …')`, `run(f'scrot {p}')`, `os.system("""scrot a.png""")`,
      `exec.Command("grim")`, and the run calls of Lua, R, PHP and Ruby's Open3:
      `os.execute`, `system2`, `shell_exec`, `passthru`, `proc_open`, `capture2` and the like;
      `RUN_CALLS`, `desktop.rs:497`), in a call with no parenthesis (Ruby's and Perl's
      `system "screencapture"`, `Kernel.exec "scrot"`, `Process.spawn "…"`), as a keyword
      argument (`Popen(executable='scrot')`), after `-c` (`['sh', '-c', 'xdotool key a']`), after
      `do shell script` in any case, `Start-Process` or a notebook's `!`, behind `;`, `&`, `|`, a
      backquote or `$(` in a string, behind a wrapper in any of those places (`env`, `nice -n 10`,
      `timeout 5`, `sudo`, `caffeinate`, as words or as list items; `WRAPPED`, `desktop.rs:518`),
      or with its folder (`"/usr/sbin/screencapture"`; `PROGRAM_CALL`, `desktop.rs:542`); and a
      program put in a variable the code then runs (`cmd = ['screencapture', …]` or
      `cmd = ['nice', 'scrot']` then `subprocess.run(cmd)`, `$exe = 'nircmd.exe'` then
      `& $exe`; `program_run_from_variable`, `desktop.rs:629`). `"System Events"` counts with its
      quotes escaped once or twice (`\"System Events\"`, `\\"System Events\\"`). A program's name at
      the start of a line or as a plain quoted word is not read there, so a list of tools one per
      line and a label such as `'grim'` stay allowed under these names, and so does
      `command -v xdotool`, a lookup.
    - A shell script is read as the command it is, as an argument named `command` is, the secret
      rules included: `#!/bin/bash` then `scrot a.png`, `set -e` then `scrot a.png`,
      `cd /tmp && scrot a.png`. Installing and searching stay allowed there, as in any command.
      On a Windows host every script is read two ways, as any command is there, by every rule
      (`scan_desktop_value`, `resolve.rs:1426`): with `\` as an escape, so a line ending in `\`
      is joined to the next, and with `\` as a path separator, so it is not. The script is
      refused if either reading refuses, whatever its first line says. A `#!` line does not say
      which shell runs the rest: cmd fails on that line and goes on to the next, and PowerShell
      reads it as a comment, so `#!/bin/sh`, then `cd \`, then `scrot a.png` runs scrot on
      Windows, while a POSIX shell joins the last two lines into `cd scrot a.png` and runs
      nothing. Text with no `#!` line says no more: cmd, and PowerShell by default, go on past a
      line they cannot run, so `set -e` or `export X=1` does not name the shell either.
      Reading both ways costs one over-block on Windows, accepted because it errs on the safe
      side: a setup script with a package name on a line a `\` continues, such as `#!/bin/sh`,
      `set -e`, `apt-get install -y \`, `  xdotool \`, `  scrot`, is refused on a Windows host,
      `#!` line or not, because the second reading runs `  xdotool \` as a command. It is allowed
      on macOS and Linux, and on Windows too when the package names share one line
      (`apt-get install -y xdotool scrot`). An install with no line that reads as a shell
      script's (no `#!`, `set -e`, `sudo` or `cd`, only `apt-get install -y \` then `  xdotool`)
      is not read as a script at all under a name that says neither code nor command, so it is
      allowed on every host; under `command` it is read as a command, both ways on Windows, and
      refused there like the setup script.
    - A string that holds an object or a list as JSON text (`{"params": "{\"code\": …}"}`) is
      read field by field the same way (`desktop_in_json`, `secret_guard.rs:1552`, asked at
      `secret_guard.rs:992`): a field named as a command as the command it is, a field for text a
      tool writes not at all, and every other field, a code field's included, by what it says.
      Only a field named as a command gets the other secret rules inside; for the rest they read
      JSON text as the string it is, as before, so a figure's script inside a stringified payload
      stays text. A string that is itself a JSON string, code encoded once more with its quotes
      and line breaks escaped (`"\"import pyautogui\\npyautogui.screenshot()\""`), is decoded
      and read by what it says under the name it came under (`encoded_json`).
    - A program an argument names and the arguments beside it are read as one command line, the
      secret rules included (`command_lines`, `secret_guard.rs:1495`, asked for every object of
      the call and of JSON text): a field naming a program (`program`, `executable`, `exe`,
      `binary` as a word of its name, `bin`, `prog`) is read as the command it starts, and with
      an `args`, `argv` or `arguments` field beside it as that command with those words
      (`{"program": "screencapture", "args": ["-x", "a.png"]}`, `{"executable": "/usr/bin/xdotool"}`);
      a `command` or `cmd` field with such a field beside it too (`{"command": "ffmpeg", "args":
      ["-f", "x11grab", …]}`); and a list under `argv`, `command` or `cmd`, or under a program's
      name, as its words (`{"argv": ["scrot", "a.png"]}`). The words are quoted as a shell reads
      them back, so `{"program": "python3", "args": ["-m", "pytest", "-q"]}` and `ffmpeg` on a file
      stay allowed.

    Text a tool writes or types is not judged (`is_text_key`, `desktop.rs:1195`): `file_text`,
    `content`, `new_str`, `old_str`, and the `text` and `value` Copilot types or sets. No
    argument of the shipped Biorouter Copilot is judged: dispatch moves each of its strings
    under `text` first (`FreeTextFields::CopilotArguments`,
    `crates/biorouter/src/agents/extension_manager.rs:1832`), where the secret scan still
    reads it;
  - a script file a program that reads code runs (`python3 shot.py`, `bash shot.sh`,
    `./shot.sh`, `uv run shot.py`; `refuse_desktop_scripts`, `resolve.rs:1459`, and
    `judge_script`, `desktop.rs:1260`): a regular file with a script's extension or a `#!` line,
    its first MiB, at most 16 files in one scan (`desktop.rs:219`, `desktop.rs:222`). A compiled
    AppleScript cannot be read, so one that `osascript` runs is refused. The same command may
    write the script before it runs it (`echo … > x.py && python3 x.py`, `… | tee x.py`,
    `Set-Content x.py …`), so the file on disk is not what runs: when the command names the
    script's file anywhere but in the word that runs it, the command's own text is judged as the
    script too, with `\n` read as a line break as `printf` writes it (`resolve.rs:1499`);
  - a package runner's words, and the package it fetches as an import (`npx`, `bunx`, `pnpx`,
    `uvx`, `npm exec`, `pnpm dlx`, `yarn dlx`, `bun x`, `pipx run`, `uv tool run`;
    `package_runner`, `desktop.rs:1212`, asked by `refuse_desktop_package`, `resolve.rs:1335`),
    so `npx screenshot-desktop`, `npx -y robotjs` and `uvx mss@9.0.1` are refused; installing one
    (`npm install robotjs`, `pip install pyautogui`) is not.

**What stays allowed.** Opening a file or an app (`open`, `xdg-open`, `start report.html`,
`Start-Process notepad.exe`), notifications and dialogs (`display notification`, `notify-send`),
a named app's own Apple Events (`tell application "Music" to pause`), sounds, the clipboard,
`ffmpeg` on a file, and finding, installing, reading, searching, writing and testing these tools:
`which xdotool`, `command -v cliclick` (`is_lookup`, `desktop.rs:290`), `xdotool --version`,
`brew install cliclick`, `pip install pyautogui`, `rg -n "System Events|pyautogui" src/`,
`cat notes.md`, a data here-document body, a `text_editor` write, `git commit -m` with a
backquoted name in it, and `python3 -m pytest`. Selenium's and Playwright's `send_keys`,
`sendKeys` and `page.screenshot` drive the tool's own browser and stay allowed.

**The refusal** (`crates/biorouter-mcp/src/secret_guard.rs:1242`) reads: "The command is
blocked: it names {words}, which captures the screen, reads which app or window is in front or
lists other apps' windows, or fakes clicks or key presses, and Biorouter never does that from a
shell or a script in any chat; if the task needs it, tell the person, who can run it themselves
in a terminal." `{words}` are the words it was refused for, as the command wrote them, with the
script file's name when the words were found in one. A word found in a here-document body gets
the note every refusal there gets (see "Here-documents"). The refusal names no tool or
capability, so a chat where Copilot is not offered learns nothing about it
(`desktop_refusal_names_no_capability`, `secret_guard.rs:5145`), and no `.biorouterignore` line reopens it, because it
names no path for a negation to match. Biorouter Copilot's engine is started by Copilot's own
tools directly (`spawn`, `crates/biorouter-mcp/src/computer_use/runner.rs:427`), never through a
shell, so the rule does not touch it.

**Where it holds.** Nothing changed at a call site; each door already asks the resolver:

- `developer__shell`, checked before anything runs
  (`crates/biorouter-mcp/src/developer/rmcp_developer.rs:1949`), so a background job
  (`rmcp_developer.rs:1975`) is refused the same as a foreground command;
- every tool call of every extension, at dispatch (`secret_guard_denial`,
  `crates/biorouter/src/agents/extension_manager.rs:5483`, called at `extension_manager.rs:6634`):
  an argument whose name says `command`, `cmd`, `script` or `shell` is read as a command
  (`key_kind`, `crates/biorouter-mcp/src/secret_guard.rs:1365`), as is one naming a program,
  alone or with its arguments beside it, one whose name ends in the word `code` or `script` as
  code, and one under any other name as code when it reads as code and as a command when it
  reads as a shell script,
  so Compute's `compute_run` and `compute_python` and a third party's tool are refused too;
- a Code Execution script: its source is left out of the dispatch scan, but each tool call it
  makes, a nested `shell()` included, comes back through dispatch and the Developer shell's own
  check (`FreeTextFields`, `extension_manager.rs:1639`);
- Crew: a Crew tool call passes the dispatch scan like any other, and a full-access request is
  read again against the server account before it is sent (`refuse_remote_secrets`,
  `crates/biorouter/src/crew/mod.rs:5971`), as a `remote.shell` command and as a
  `remote.execute` argument list.

Like the rest of the guard, the rule prevents accidents by a cooperative model: it reads what a
command says, and does not chase a word a program builds while it runs (see "Known gaps").

### Templates

`.env.*` also matches the templates a repository commits next to its `.env`, which hold variable
names and no values. Since issue #522 the floor reopens them by exact name
(`DEFAULT_SECRET_TEMPLATE_EXCEPTIONS`): `.env.example`, `.env.sample`, `.env.template`,
`.env.dist`, `.env.tpl`, `.env.defaults` and `.env.<anything>.example`, at any depth. Both guard
constructors add these negations right after the floor and before any `.biorouterignore`, so a
project or the global file can deny a template again with an ordinary pattern
(`issue522_explicit_project_policy_can_still_deny_a_template`). A template is read in any case:
`.env.Example` and `.ENV.EXAMPLE` both open the template on APFS and NTFS. The floor's patterns are
case-sensitive, so `.env.Example` matched `**/.env.*` and missed the lowercase exceptions, and was
refused until `SecretGuard::is_denied` reopened it. It reopens such a name only when the floor's
own `**/.env.*` line is the only one that denied it, and the whole path in lowercase is not denied,
so a `.biorouterignore` line that names the template in either case still holds
(`a_template_spelled_in_another_case_is_readable_and_nothing_else_is`). What stays refused:

- every other `.env` name, including `.env.local`, `.env.production` and `.env.example.bak`;
- a template that is a symlink, which is judged as the file it reaches, so a link from
  `.env.example` to `.env` is refused (`issue522_template_alias_cannot_reopen_a_real_secret`);
- a glob that could reach a secret beside the template: with `.env.local` in the folder,
  `cat config/.e*` is refused, while `cat config/.[e]nv.example` is not;
- the destination of `cp config/.env.example config/.env`, which the refusal names on its own;
- a real `.env` name in another case, such as `.Env.local` or `.env.Production`, which folds to a
  name that is no template.

## Where it runs

| Place | What it checks |
|---|---|
| `ExtensionManager::dispatch_tool_call` (`secret_guard_denial`) | Every tool call's arguments, for every extension. The one choke point every call passes. The free text of the shipped Todo tools and the source of `execute_code` are left out, and the script of a custom figure drawn by Biorouter's own figure code is read as text; see "Free text" below. |
| The plot's dry run (`figure_worker.rs`) | Nothing path-shaped: a plot's `script` was already judged at dispatch, as text. The worker that runs it is a process with an empty environment and no file, network or process access, so a path or a command in the script opens nothing. |
| Developer server, `validate_shell_command` | `developer__shell`'s command, from the directory it will actually run in. |
| Developer server, `is_ignored` | `text_editor` and `image_processor` paths, after symlinks are resolved. |
| `call_tool_withholding_secrets`, inside the dispatched future | Every tool **result** and error, before any model sees it. |
| Biorouter Copilot tools | Nothing path-shaped for the argument scan to judge: their arguments name a display, an application or an element, not a file. The result redaction applies to their text, not to their screenshots. |
| `/headless/fs/read` and `/headless/fs/artifact` (`refuse_floor` in `routes/shell.rs`) | The file a served page's preview asks for, or any caller holding the daemon secret (which a public chat's shell can recover), after its links are resolved: the floor and the nearest project `.biorouterignore` refuse it whether or not it exists, and a text body the route does return passes the output redaction below. Both routes ask the same question, so they cannot disagree about a file. |

The command argument checks share one resolver, so they cannot disagree about what a command means.
The screen, front app and fake input rule (above) is part of that resolver, so it holds at each of
these doors; its "Where it holds" paragraph names them, with a Code Execution script's nested calls
and a Crew request.

## How a command is judged

### What was wrong (H1)

The scan used to split a command on whitespace, match each token against the patterns as a
literal path, and let a match through unless that literal existed on disk. Measured on
2026-09-10 from a public-model chat in Auto mode: `cat /Users/…/.aws/credentials` was refused,
while `cat ~/.aws/credentials`, `cat $HOME/.aws/credentials`, `cat …/.aws/cred*` and
`cd …/.aws && head credentials` all returned the AWS key, as did `~/.ssh/id_ed25519`,
`~/.ssh/*.pem` and `~/.config/biorouter/secrets.yaml`. The pattern matched `~/.aws/credentials`
— the matcher treats `~` as an ordinary directory name — and the `exists()` check then asked
about a directory literally named `~`, found none, and let the command run.

### What happens now

A command is read the way the shell will read it, by the resolver under
[`crates/biorouter-mcp/src/secret_guard/`](../../crates/biorouter-mcp/src/secret_guard/):

- **Quoting** (`lex.rs`). Quotes are removed and pieces concatenated (`cred""entials`,
  `cred\entials`, `$'cred\x65ntials'`), and each character keeps whether the shell may still
  treat it as glob syntax.
- **Expansion** (`expand.rs`). `~`, `~user`, `~+`, `$VAR`, `${VAR}`, `${VAR:-default}`, brace
  expansion (`{credentials,config}`), zsh alternation and bash extglobs (`(credentials|config)`),
  and values assigned earlier in the same command (`H=$HOME; cat $H/.aws/credentials`). A value
  that cannot be known yet — a command substitution, a variable nothing set — is kept as an
  explicit hole rather than guessed. Whether a glob character in a variable's value is live is
  decided where the variable is used, as the shell decides it. No shell globs a scalar
  assignment, so a value is stored as text, however it was quoted: since 2026-12-03 (OP-P0-03)
  `A="$HOME/.aws/cred*"; cat $A` and `F=cred*; cd ~/.aws; cat $F` are refused, because the `*`
  globs when the variable is used without quotes, while `F=cred*; cd ~/.aws; cat "$F"` reads a
  file literally named `cred*`. Until then the variable reading kept the quotes at the
  assignment and took `$A` in the first command as that literal name.
  `A="$HOME/.aws/cred*"; cat "$A"` is refused, as on `main`, and not by the variable reading:
  the code pass over the whole command, the one that judges path literals inside code (the
  **Nested scripts** item below), reads a word with a `/` in it through its quotes, so it globs
  `$HOME/.aws/cred*` where the assignment writes it, however `$A` is used later. `cred*` holds
  no `/`, so that pass does not read the `F` assignment as a path. A `for` list's
  glob (`for f in ~/.aws/*; do cat "$f"; done`) and a script's arguments stay a glob however they
  are quoted later, since the shell expanded them before the loop or the script began, and so
  does a copy of one (`G=$f`), which holds the names the pattern matched. An assigned value is
  also judged at the assignment as a path with its unquoted characters globbing, which no shell
  does there but which can only refuse more (`A=$HOME/.aws/cred*` is refused by itself).
- **Word splitting** (`resolve.rs`, since 2026-12-03, OP-P0-03). A variable or a command
  substitution outside double quotes reaches a program as one argument per field, so each field
  of such a word is judged as a path of its own, beside the whole reading, which is judged as
  before (`Resolver::split_fields`): `A="$HOME/.aws/credentials /dev/null"; cat $A` and
  `A="/etc/hosts $HOME/.aws/credentials"; cat $A` are refused, and so is a recursive reader whose
  folder is one field of such a word. Fields are cut at blanks and at each value the command or
  the environment gives `IFS` that the guard knows, and only where an expansion put the
  separator: a separator the command wrote in quotes never cuts, and a word that writes an `IFS`
  character without quotes is not cut at that value, so `IFS=:; B=; cat /tmp/notes:.env$B` reads
  the one file `main` reads. A value it cannot know adds no separator, so
  the word is read whole and at blanks, and nothing is refused as too complex for it. At most
  1024 fields of one word are judged on their own; the rest are left to the whole reading.
  `FILES="data.csv src/main.py"; cat $FILES`,
  `A="$HOME/.aws/config $HOME/.ssh/id_ed25519.pub"; cat $A` and
  `IFS=$(printf '\n'); for f in $(ls); do wc -l $f; done` stay allowed.
- **Where the command is** (`resolve.rs`). The set of directories the command may be in is
  tracked through `cd`, `cd` with no argument, `pushd`, `CDPATH`, and a sibling
  `working_directory` argument, and, since the OP-P0-03a review, through the folder a wrapper or
  an archiver moves to before it reads a path: `env -C DIR` and `--chdir`, `sudo -D DIR` and
  `--chdir`, `unshare` and `nsenter --wd`, `systemd-run --working-directory`, and `tar -C DIR`,
  `--directory` and `jar -C DIR`. Outside a single archive invocation, the set only grows
  because the resolver does not follow control flow. After `cd ~/.aws; cat credentials`,
  `credentials` is judged in both the old directory and `~/.aws`, and so it is after
  `env -C ~/.aws cat credentials`.
- **Globs** are matched against what the directory really holds (`cred*` finds `credentials`),
  honouring the shell's rule that `*` does not reach a dot-file unless `shopt -s dotglob`,
  `GLOBIGNORE`, `setopt globdots` or a zsh `(D)` qualifier turned it on. `**/` is expanded by a
  bounded walk that, like zsh, does not enter dot-directories or follow symlinked ones.
- **Symlinks** are resolved before the final match, so a link into `~/.aws` is judged as
  `~/.aws`. On macOS `realpath` also returns the on-disk case, and every match is made with
  case folded, because on APFS and NTFS `~/.AWS/Credentials` opens the real file.
- **Nested scripts** are followed: `sh -c` / `bash -c` anywhere in a command (including after
  `find -exec`, `xargs` and `sudo`), `eval`, here-documents, command substitutions, and the
  strings code hands to a shell (`os.system("…")`, backquotes, AppleScript's
  `do shell script "…"`). Path literals inside code (`python -c "open('…')"`) are judged too.
  Since 2026-12-05 a Windows host also reads a path written with `\` in code
  (`open(r"C:\Users\me\.aws\credentials")`, `%USERPROFILE%\.aws\credentials`,
  `~\.ssh\id_rsa`) as its `/` spelling and judges it by the same rules, while a regular
  expression, a string escape or LaTeX that puts at most one name after a `\` is not read
  as a path, and a unix host, where `\` is part of a file name, reads such code as before.
  The refusal names the path inside the script and what it resolves to:
  `bash -c 'cat ~/.aws/credentials'` is refused as `~/.aws/credentials`, resolved under `HOME`,
  not as the whole script joined to the working directory. When the script cannot be read far
  enough to name a path, the refusal quotes the script itself, still with no file let through.
- **`find -name`** patterns are judged as the file names they will find, so
  `find ~ -name credentials -exec cat {} \;` is refused.

Each resolved path is matched component by component against the deny set.

### Fail closed

**A match is a refusal, whether or not the file exists.** Existence is consulted in exactly two
places, and both can only add a refusal: glob expansion, and symlink resolution. Consequences
worth knowing:

- Creating a file whose name is in the deny set (`echo X=1 > .env`) is refused. `text_editor`
  always refused that; the shell now agrees with it.
- A command that merely *names* a protected file — a commit message, an `echo` into
  `.gitignore`, `ls -l ~/.ssh/id_ed25519` — is refused, because the literal pass sees the name.
  The literal pass judges each word of a value, and the whole value as one more path, except
  for a command line of several words, whose words the resolver reads: until issue #522 it took
  a whole command line as one path too, so `cat config/.env.example | head` was refused because
  the text after its last `/` matches `.env.*`. Prose keeps the whole-value candidate, because an
  unknown tool may take a path with spaces (`/keys/My Server.pem`) under a key that does not
  look like one, so a template mentioned in prose and followed by more words is still refused
  there unless the tool is one of those under "Free text" below.
- A project `.biorouterignore` rule applies to files that do not exist yet: with `*.log` in it,
  `cmd > build.log` is refused.

In each case a negation in `.biorouterignore` reopens one specific file on purpose.

One consequence a negation does not undo: **a floor entry's last name reaches further than its
path.** Where part of a path is unknown (next section) and in `find -name`, the known end is
compared with the *end* of each floor pattern, so a pattern's final component refuses on its own.
That is how `find . -name '*.json'` was already refused (it could name `.codex/auth.json`).
Measured when Q4-56 landed, the new entries add `find . -name '*.yml'` and
`find . -name hosts.yml` (from `.config/gh/hosts.yml`), `find . -name config` and
`find . -name 'config*'` (from `.kube/config` and `.docker/config.json`),
`cd "$(git rev-parse --show-toplevel)" && cat config.json`,
`cat "$(git rev-parse --git-dir)/config"` and `cat $UNSET/config.json`. Known paths are
unaffected: `cat .git/config`, `cat src/config.json`, `cat inventory/hosts.yml` and
`git config --list` all run. This comparison reads the built-in floor only, so a
`.biorouterignore` negation does not reach it; spelling the path in full does.
`.config/gh/hosts.yml` buys the least for its cost, because the output redaction already
recognises the `gh[pousr]_` token it can hold, and is the entry to revisit first if the collateral
proves expensive.

### Free text

An argument holds text when every word of its name says so (`key_names_text` in
`secret_guard.rs`): `text`, `content` or `string`, alone or after `file`, `new` or `old`, as in
`file_text`, `new_str` and `fileContents`. `description` is not one of them: it holds the letters of
`script`, so it is read as a command, as before. A text is read word by word as written
(`find_denied_in_text`), with the quotes around a word taken off, and is refused when it holds:

- a word that spells a protected file together with its folder (`config/.env`,
  `/srv/app/server.pem`);
- a protected file reached through a hidden folder or file directly inside a home folder
  (`~/.aws/credentials`, `$HOME/.ssh/id_rsa`, `/home/x/.config/biorouter/secrets.yaml`,
  `C:\Users\x\.aws\credentials`), which is found inside code and punctuation too, as in
  `open("/home/x/.aws/credentials")`. One deeper down is not, as in `open("~/work/.env")`, nor is
  one in a home folder whose name has a space in it or that is written `~name`;
- one line that is such a path when all of it is taken as one path, whose name may then hold a
  space (`~/Library/Application Support/Google/Chrome/Default/Login Data`). The guard cannot tell
  that from a sentence, so a one-line text that has a slash in it and ends as a pattern such as
  `*.pem` asks (`Rename TLS/SSL settings file to server.pem`) is refused too, as it was before. The
  same sentence with a name that has to match whole, such as `.env` or `id_rsa`, passes;
- a `file:` address that names one, judged as in every other argument: decoded, and with its links
  followed. A private reviewer link is refused too.

Nothing else in it is expanded or looked up on the disk, so a link that a plain path names is not
followed. A path is not tidied first either, so `~/.aws//credentials` passes. A bare name or a
pattern (`.env`, `./.env`, `**/.env`, `certs/*.pem`) is allowed, so a `.gitignore`, a README or a
test can be written. A project's or a system's file is refused when it is a word of its own, with or
without quotes (`x = "config/.env"`). With punctuation or other code against it, it usually passes
(`config/.env,` and `load_dotenv("../.env")`), but not for every name on the list
(`open("config/.env.local")` is refused).

The desktop rule never took `contents`, `new_string` and the other names it does not list
(`is_text_key` in `desktop.rs`) for text. It still judges those by what they say: a text that
reads as a shell script and the commands in a JSON text are read as commands there, with every rule
for a command. Much program source reads as one, so it can still be refused under those names, as
before. `text`, `file_text`, `content`, `new_str` and `old_str` are not judged by that rule.

The scan cannot tell which tool any other key belongs to, so a slash path in prose (`message`,
`code`, any key it does not know) is judged as a possible file access. That has to hold for `code`:
under Compute or an external runner it is a program that can open the path.

The dispatch boundary does know the tool, and since issue #522 it treats the free text of a few
shipped extensions, and of the Application Drafter's own `appcontrol`, on its own terms
(`FreeTextFields` in
[`crates/biorouter/src/agents/extension_manager.rs`](../../crates/biorouter/src/agents/extension_manager.rs)):

- **Todo**: `todo_write`'s `content`, the `items` of `todo_add` and `todo_expand`,
  `todo_update`'s `text` (top level and in each `updates` entry), and `plan_write`'s `plan`.
  The text is stored in the checklist and shown back to the model; the Todo handlers never
  open it. A todo item such as "configuration/.env copy still needs the user" is admitted.
- **Code Execution**: `execute_code`'s `code`, and the `description` of each `tool_graph`
  node. The script runs in a sandbox with no file or process access of its own. Every tool
  call it makes is dispatched back through `dispatch_tool_call` with its evaluated arguments
  and judged there, which is also the only place a path the script assembles at run time
  (`"configuration/" + ".env"`) can be seen.
- **Figures**: the `script` of a custom figure (kind `custom`) or of a plot (kind `plot`) drawn
  by Biorouter's own figure code: the built-in A2UI server's `render_figure` and
  `render_dashboard`, and the Application Drafter's `ui_figure`. It is not left out: it is read as text, as the `html` and `css` beside it
  always were. What no longer happens is reading it as a shell command because its key contains
  "script". Each object literal of the JavaScript was a brace expansion, and an ordinary figure
  was refused because "the command nests shells too deeply". The figure code puts the script in a
  sandboxed page that has no file access and no network, and nothing runs it as a command. The
  server's own limit on its size (256 KiB, 32 KiB for a plot) is unchanged. A plot's script also
  runs once before the page is made, in a worker the binary starts for it, and the worker has no
  file, network, process or environment access, so reading the script as text stays right.
- **Developer**: since 2026-12-16, the `file_text` of `text_editor`, the text a write puts in a
  file. It is not left out: the scan reads it as text, the way it reads a figure's script (see
  "What is judged inside a figure's script" below). Before, its key holds the word `file`, so the
  whole body was read as one path whose braces the guard expands, and an ordinary page or script
  was refused with "could not verify which files". Since 2026-12-23 the scan reads `file_text` as
  text under any tool, so this entry changes nothing by itself.
  The tool writes the text and never opens it as a path or runs it. Where the text goes is
  judged as before: `path`, `file_path` and `command` keep their reading, so a write to `.env`
  or to `~/.aws/credentials` is still refused.

Only a string in exactly those places is treated so, and only in the copy the scan reads; the
tool receives the original arguments. Every other field of those calls, a value of the wrong
JSON type, a client injected under the same name instead of built by the shipped registry (for
`appcontrol`, a server of any other type), a nested key such as `todo__x`, and every other
extension, Compute included, is scanned as before. So a `command` beside a figure's script, the
`script` of any other tool, and an outside server with a tool called `render_figure` are judged
as commands.

#### Which string is a figure's script

The scan keeps no list of places of its own. It reads the call with the figure code's own readers
(`RenderFigureParams`, `RenderDashboardParams`, `RenderCustomParams` and `RenderPlotParams` in the A2UI server, and
`FigureParams` in the Application Drafter), so a script is found where that code will take it
from and nowhere else (`figure_scripts` in `extension_manager.rs`). To learn which string that is,
each string under a `script` key in the scan's copy is first swapped for a marker that holds a
random id, the copy is read, and a marker the reader hands back as a custom figure's script is
one. Every other marker goes back as it was. The one rule copied rather than called is the server's
private `normalize_tool_name`, which reads a figure tool's name as a model wrote it; a test holds
the copy to the server's function letter for letter and by what the server draws for thirty
spellings.

These are the shapes covered:

- **`render_figure`** with kind `custom`, in any spelling the server takes (`custom`, `Custom`,
  `render_custom`, `render-custom`): the `script` of the payload. The same for kind `plot`, whose
  payload is read as `render_plot` reads it, `input` for `table`, controls keyed by name and a
  stringified `data` included. A plot's table is not its script, whatever its columns are called:
  a column named `script` is read as a command and one named `description` as prose, as before. The payload is the first of
  `data`, `params`, `arguments` and `args`, or else the rest of the call. When the call has no
  `kind`, the whole call may sit one level down in one of those four keys.
- **`render_dashboard`**: the same, for each panel in `panels` and in `sections[].panels`, when
  the panel's figure names `render_figure` with kind `custom` or `plot`, or `render_custom` or
  `render_plot` with the payload in `data`. The figure's tool is read from `tool`, `type`, `name` or `kind`, in any spelling the
  server takes (`Render Figure`, `figure`, `custom`), and its arguments from `params`,
  `arguments`, `args` or `input`, or else the rest of the figure. When the report has no
  `title`, the whole report may sit one level down in `data`, `dashboard` or `report`.
- **`ui_figure`**: the `args` of the tool it names (`render_figure`, `render_custom`,
  `render_plot` or `render_dashboard`, in any spelling the server takes), read as above.
- In each, the payload must be one `render_custom` can read: it has a `title` and an `html`, and
  its `script` is a string. A plot's must be one `render_plot` can read: a `title` and a string
  `script`. A payload its tool cannot read draws nothing, so it gives nothing.

These are judged as before, so a script in them that reads as a refused command is refused:

- every other kind, and a report's panel of any other kind, even with the same payload;
- a figure whose kind only its `id` gives (a figure already in the chat): the call has to say
  `custom`;
- `stored`, the key that says what a figure already is, for the two a2ui tools. Only the agent
  writes it there, and it takes a model's copy off before the server reads the call
  (`FigureCall::prepare`), so the scan reads the call without it too. A report forged in `stored`
  earns nothing there. `ui_figure` has no such step, so nothing is removed: the scan reads
  `stored` where the server does. In a report's `args` the server draws a forged `stored` report,
  and its custom panels are read as text, as the same panels sent whole are. Anywhere else in a
  `ui_figure` call the server reads no `stored`, so a script there is judged as a command;
- the script's other spelling, `javascript`. The server takes it, but its key contains "script",
  so the scan still reads it as a command. (`js` was read as prose already.)
- every other field, a `script` anywhere the figure code does not take one, and a script that is
  not a string.

A value sent as a JSON string (a stringified `data`, `panels` or `args`) needs nothing here:
inside a string the scan reads text already.

#### What is judged inside a figure's script

Read as text, a script is not judged word by word as a command is. A `text_editor` write's
`file_text` is read the same way. Only these things in it are judged:

- a word with a path separator (`/` or `\`) that spells a file with its folder, as a path against
  the deny list. A word is what whitespace separates, with quotes at its two ends taken off. A
  protected file reached through a hidden folder or file directly inside a home folder is also
  found with code around it;
- a text of one line, which is also taken whole as one path (see "Free text" above);
- a `file:` address anywhere in it, decoded and resolved as the path it names;
- a private reviewer or embargo link anywhere in it.

Nothing else in the script is judged: not a command (`cat`, `rm`), not a path the script puts
together (`"configuration/" + ".env"`), and usually not another path joined to other code with no
space. In a text of more than one line, a bare file name with no separator (`'.env'`) is not judged
either. Measured on 2026-12-23:
`const a = 'configuration/.env';` and `load("configuration/.env")` are admitted, while
`x = '~/.ssh/id_rsa';`, `fetch('file:///srv/project/.env')` and `// from configuration/.env` are
refused. That is enough here because the script runs only in a sandboxed page with no file access and
no network: a path written in it opens nothing. The `html` and `css` beside it are judged as prose
under a name the scan does not know.

For a `text_editor` write the reason is that the tool only writes the text. A file it writes can
be run later, which is beyond the check (see "Known gaps"), so a protected path written out in
it is still refused: `cat ~/.aws/credentials` and `scp $HOME/.ssh/id_rsa backup:keys/` in a
script's text, a link to `file:///srv/project/.env` and a Zenodo reviewer link in a page's text.

#### The Application Drafter's `ui_figure`

`ui_figure` draws the same figures: it hands its `tool` and `args` to the A2UI server's own
`render_standalone_figure`. So it takes a custom figure's script too (through `render_figure` with
kind `custom`, `render_custom`, or a report with custom panels), and before this change a live
call with one was refused, because the script sat at `args.data.script` and was read as a
command.

It is covered because Biorouter can tell its own server from any other by something a caller
cannot forge. `appcontrol` is never built by the shipped registry, so `trusted_bundled` cannot
say whose it is: each app's agent gets it from `add_inprocess_server` (in `routes/apps.rs`). That
function now records the Rust type of the server it was given (`Extension::served_by`), and only a
value of `AppControlServer` gives that type, whose own code then answers the calls. A name and a
configuration can be copied; a type cannot. A server of any other type under the name
`appcontrol` records its own type, and a client handed over ready-made with `add_client` records
none; both are judged as before. The figure is shown in the app's page in a frame with `sandbox="allow-scripts"` and an
opaque origin, under the daemon's own figure-frame policy, and is never run as a command. The rest
of `appcontrol`'s tools (`ui_html`, `ui_render` and the others) are judged as before.

### Paths that cannot be known before the command runs

- When part of a path is a hole, the path is refused if the directory it would be read from
  directly holds a protected file (`cat ~/.ssh/$(ls ~/.ssh | head -1)`), or if its known end could
  complete a deny pattern (`cd "$(…)" && cat credentials`). A known final name that is a
  template the guard reopens is not such an end, so
  `cat "$(git rev-parse --show-toplevel)/config/.env.example"` runs.
- A glob that cannot be expanded — too many entries, or a walk past its budget — is refused if
  the directory it would expand in holds a protected file.
- A word that is *entirely* unknown (`cat "$(ls *.csv)"`) is not refused: refusing it would
  refuse every command substitution. That residue is what the output redaction is for.

### Here-documents

Every here-document body used to be read three ways: as a script, as code, and again inside the
whole command's code pass. That is right when something runs the body (`bash <<'EOF'`,
`cat <<'EOF' | sh`, `python3 - <<'EOF'`), and it refused ordinary file writes (#546).
`res$IHS[is.finite(res$IHS)]` in an R script read as a path with an unknown middle whose end
could spell `credentials`; a backquoted R expression in Markdown read as a command substitution;
and a 600-word prose body spent the 512 symlink resolutions on words that name nothing, then
failed closed as too complex.

The lexer (`lex.rs`) now records four facts about each here-document: whether the delimiter was
quoted, whether every POSIX shell reads that delimiter the same way, whether a line equal to it
ended the body, and the body's byte range in the input. The delimiter word is always read with
POSIX quote removal, under the Windows grammar as well, because `<<` is POSIX syntax: otherwise
the Windows reading of `\EOF` keeps the backslash, never meets the `EOF` line, and turns the
rest of the input into body. Only that word is read this way; the next word gets the pass's own
grammar back.

A body is **data** when all of this holds:

- Every command in the input is a plain file write, `cat > FILE <<'EOF'` (or `>>`, `>|`, `<<-`,
  redirections in any order), joined only by newlines, `;`, `&&`, `||` or `&`. `FILE` is literal
  text. Since 2026-12-16 a read-only look at the files those writes write may sit beside them
  (below).
- The delimiter is quoted (`'EOF'`, `"EOF"`, `\EOF`, `'E'OF`) and made only of letters, digits,
  `_`, `.` and `-`.
- A line equal to the delimiter ends the body.

A look is one of a closed list (`inspection` in `resolve.rs`): `ls` with flags from `1AadFhlns`,
`wc` with flags from `clmw`, `stat` with `-L`, `file` with flags from `bhiL`, each naming at least
one file, or `test` or `[ … ]` with one of `-s`, `-f`, `-e` or `-r` and one file. No flag on the
list takes a value or reads names from a file. Every file a look names must be one a write in the
same input writes, spelled the same way, by a name no shell expands: literal text whose unquoted
parts hold only letters, digits and `._/+,@%:-`. With a look in it, the input may be joined only
by newlines, `;`, `&&` or `||`, never `&`. A look reads no file the input did not just write and
runs nothing, so it cannot run a body. Its words are still judged by the ordinary walk, so a
written name that is a link into a secret store is still refused. So this keeps its body as data:

```bash
cat > a.html <<'EOF'
<!doctype html><p>Dose response</p>
EOF
test -s a.html && wc -c a.html
```

Each of these beside a write keeps the script reading of every body
(`g2_checks_that_could_reach_more_than_the_written_file_keep_the_script_reading`): a look at a
file the input did not write, or by another spelling (`wc -c b.html`, `ls -l ./a.html`,
`test -s A.html`, `ls -l` with no file); anything that runs or reads out the file (`bash`, `sh`,
`Rscript`, `source`, `.`, `eval`, `exec`, `chmod +x`, `head`, `cat`, `less`, `xargs`); a flag
that takes a value or reads names (`file -f`, `wc --files0-from=…`, `stat -f FORMAT`, `ls -I`,
`ls --`); `test` with any other test, a `!` or a second term; a prefix or wrapper (`\ls`, `'ls'`,
`X=1 ls`, `sudo`, `env`, `command`); a redirect, a variable, a substitution or a glob; and a pipe,
a group, a subshell, `&` or an `if`. A real credential read is refused whatever the body: `wc
~/.aws/credentials`, `stat` of a path through a link into `~/.aws`, and a write to a link into a
secret store followed by `test -s` or `wc -c` of it.

Anything else keeps the three readings: an unquoted delimiter, `$'EOF'` (bash and zsh decode it
and dash does not, so the shells disagree on which line ends the body), a missing or empty
delimiter, a carriage return straight after the delimiter (the shell reads it as part of the
delimiter, so its body ends at an earlier `EOF\r` line and the lines after that run), a body
that runs to the end of the input, a pipe, a subshell, a wrapper such as
`sudo`, an extra argument, a target with a variable in it, and any other command in the same
input, including the `bash x.sh` that would run the file just written. Only a scan's top-level
command is classified. A body inside `bash -c`, `eval` or a command substitution stays a script,
because its output can be captured and run.

A data body is still read as a script and as code, one level deeper and with its own copy of the
directory set, because a file written now can run later where the guard cannot look inside it.
A protected path in any spelling, a link into a secret store, an unknown name in a folder that
holds a secret, nesting past four levels and a link past the symlink budget are all refused as
before. Two refusals are dropped, and both are guesses about text this command does not run:

- The known end of a partly unknown word is not matched against the floor.
- A literal path that `lstat` reports as not found is not resolved, so prose does not spend the
  symlink budget. The question is asked of the path as written, through the same lookup `open`
  makes, so a link on the way or a spelling the disk folds still finds the file and is resolved.
  Only "not found" skips; any other answer is resolved, and past the budget fails closed.

A zsh `(D)` or a `shopt -s dotglob` inside a data body applies to that body only. The command's
own code pass and dot-glob check read the command with data bodies blanked, because the body has
already been read.

A body that is not data is also read for quoted strings, each judged as one literal path:
`python3 - <<'EOF'` with `open('.env')` names the file by a string with no `/`, which the code
pass does not look for, and the script reading sees `print(open('.env').read())` as one word. A
data body skips this, because writing a file that mentions `.env` reads nothing. The literal
whitespace pass over the whole command still runs, so a protected path written out in full, such
as `~/.aws/credentials`, is refused inside a data body too.

A refusal for a word inside a body says so, and says how the body was read. A body read as a
script adds that the guard reads it as a script this command may run, that the text_editor
tool's write command is the better way to write a file, and which form is read as file content:
`cat > FILE <<'EOF'` with the delimiter quoted, joined only to more such writes or to `ls`, `wc`,
`stat`, `file` or `test -s FILE` naming the files written
(`g2_the_script_reading_refusal_names_the_data_form`). A data body adds that the guard still
reads a body written to a file, because the file can be run later. Without it, a model that wrote
the body as text looked for the refused word among its commands and found nothing. When bodies
nest, the outermost one is named, because that is the one the caller wrote. A body with a word that
stands for more names than the guard can check (`{1..100}`) names that word and says to write the
file with the text_editor tool's write command instead.

A data body is still read as a script one level deeper, so one with more brace alternatives
than the guard expands is still refused as too complex
(`g2_round1_brace_limit_write_stays_refused`). Such a page goes through a `text_editor` write,
whose text is not expanded.

### Cost

The reader check follows up to six nested runner or program expansions and checks up to 64 distinct
candidate command lines for each program word. A completed leaf at the depth limit keeps its
verdict. An additional child or distinct candidate makes the command too complex to verify.

The scan runs on every tool call, so it is bounded: at most 512 symlink resolutions, 64
directory listings of at most 4,096 entries, a 256-directory / 8,192-entry walk for `**`, four
levels of nested shells, and 2,048 path literals pulled out of code.

Each word a command uses as a path spends one of the 512 symlink resolutions and records where its
folder really is. Once they are spent, a word is still judged when it can be placed without one: a
file that is not a link, in a folder already recorded (or any number of folders below one, none of
them a link), where every name added on the way is one the disk cannot spell another way, which
means printable ASCII, no `~`, `:` or other character Windows reserves, and no trailing `.` or
space, because a case-insensitive or short-name filesystem opens the same file under such a
spelling and only `realpath` reports the real one. Any other certain path past the budget is
refused as too complex: a link, a name outside that set, a folder never seen. A glob in a
directory the listing budget can no longer read is refused as well. So a command naming 600 files
in one folder is judged in full, while 700 benign links and then one to `.netrc` is refused. Until
2026-11-17 everything past the 512th resolution was let through instead, and that command read the
password (SG-30). A path-looking string pulled out of code does not fail closed; past a budget it
keeps the verdict its spelling alone gives.

`h1_scan_cost_stays_bounded` holds a 2,000-command line, a 2,000-line here-document and a
10,000-token content field to a few seconds in a debug build.

A long path of plain names is read to its end, even one longer than any system can open, in time
that follows its length. The real folder nearest to it is found by asking about its 32 nearest
parents in turn and then by halves, and its names are joined to that folder in one step. Until
2026-12-23 they were joined one by one, which on Windows takes the square of the length: in a debug
build a path of 8,000 folders took up to 20 seconds.
`an_argument_is_read_in_time_that_follows_its_length` checks plain words and paths on every system.

Some shapes still take longer than their length, about 10 to 20 times as long for four times the
text, or worse: a path or a command of many `(`, `[` or `{`, of many variables (`$X/`) or of many
`**/`, and a command that runs many programs by path, one on each line (`a/`) or in backquotes.

## Output redaction

[`crates/biorouter/src/guardrails/secret_output.rs`](../../crates/biorouter/src/guardrails/secret_output.rs)
recognises credential material in a tool result and replaces the value with a marker such as
`[REDACTED:aws-secret-access-key]`:

- PEM, OpenSSH and PGP **private-key blocks** — the BEGIN and END lines are kept, the body is
  replaced, including a block cut off by `head` and one embedded in JSON;
- **AWS** access key ids (`AKIA…`, `ASIA…`), the 40-character secret next to one or under an
  `aws_secret_access_key`-style name, and session tokens;
- a Codex **`auth.json`**: the lowercase `access_token`, `refresh_token` and `id_token` fields
  when their value is a token of 40 or more URL-safe characters, so the file keeps its shape and
  loses its tokens, while a short value, a sentence or a path in a field of that name passes;
- values of the **provider-key store's own key names** and of names that say they hold a secret
  (`*_API_KEY`, `*_TOKEN`, `*_SECRET`, `*_PASSWORD`, …) in the YAML, env and JSON shapes that
  `secrets.yaml`, the keyring blob and `.env` files use — a bare value only when it looks like a
  literal rather than code, so `API_KEY = os.environ["API_KEY"]` is left alone. Since 2026-11-28
  a `NAME=value` pair is also read anywhere on a line, after any character that cannot be part of
  a name (a space, a NUL, a quote, a bracket, a shell separator, or the `=`, `:`, `/` or `-` of
  `--env=NAME=value`, `env:NAME=value` and a path), so a one-line `ps eww` listing,
  `/proc/*/environ` and `docker inspect`'s `"Env"` list lose their values too; until then the
  detector was anchored at the start of a line. A pair inside the value of a pair whose name is no
  secret's (`x=API_KEY=…`, `--env="OPENAI_API_KEY=…"`) is read too, in one pass over the value,
  so a long run of `A=A=A=…` costs its length. A bare value still ends at `#`, a quote, `,`, `;`,
  `&`, `|` or a closing bracket, and a bare value that looks like code is left alone, as above. A
  value in escaped quotes (`NAME=\"…\"`, a command line inside JSON) is one value. In text that
  holds NULs (`/proc/*/environ`, `env -0`) each variable runs from one NUL to the next, so its
  value runs to the next NUL or end of input, including newlines. Python's dict
  repr (`{'OPENAI_API_KEY': '…'}`, what `print(os.environ)` and `psutil` print) is read as the
  JSON shape is, and `PGPASSWORD`, `MYSQL_PWD`, `REDISCLI_AUTH`, `SSHPASS` and
  `RCLONE_CONFIG_PASS` count as secret names beside the suffix rule;
- provider tokens with unambiguous prefixes (`sk-ant-`, `sk-proj-`, `AIza`, `ghp_`,
  `github_pat_`, `xox?-`, `hf_`, and since 2026-12-22 `glpat-`, `gsk_`, `xai-`, `sk_live_` and
  `rk_live_`), and a signed web token (JWT);
- since 2026-12-22, the same secret names assigned in R (`API_KEY <- "…"`), and a REDCap API token:
  32 or 64 upper-case hex digits under a name that ends in `token`;
- since 2026-12-22, a value that looks generated under a name that ends in `password`, `passwd`,
  `passphrase`, `api key` or `private key`, in any case and spelling (`Password:`, `db_password`,
  `x-api-key:`, `apiKey`), and under `Pwd` in a connection string (`;Pwd=…`). Generated means 8 to
  200 characters with a letter and a digit. A value without quotes also has to mix three kinds of
  characters or be 20 letters and digits;
- since 2026-12-22, a value of 20 or more characters that mixes capitals, small letters and digits
  under a name that ends in `client_secret`, `access_token`, `refresh_token` or `id_token` (`accessToken`
  too);
- since 2026-11-28, the password in a URL's user information (`https://user:token@host`,
  `postgres://app:pass@db`, and with its slashes JSON-escaped, `https:\/\/user:token@host`),
  keeping the user name and host, unless it is a placeholder (`password`, `${TOKEN}`, `<pass>`);
- since 2026-11-28, the token of a private reviewer or embargo link (the five services above, in
  the escaped and encoded spellings too), including in typed resource URIs and displayed labels;
- since 2026-11-28, the `key` of the shared daemon's user-action key record, recognised by the
  record's own fields (an `instance_id` before or after the `key` in one object), and a 64-digit
  hex `"key"` on a line of its own (`grep -o`, a pretty-printed record, and what `grep` puts in
  front of a line: the file's name and a `:` or a context line's `-`, and a line number, as `grep
  -n` and `grep -rno` write it). A hex `key` beside other fields on one line, as in a cache entry,
  is left alone.

Study data can have the shape of a credential, and a value withheld by mistake is a wrong answer
nobody can see. Since 2026-12-22 these pass: a peptide that begins with the letters of an AWS key
id (on a line that does not speak of AWS, a key or a credential), degrees under `CREDENTIALS`
(`"MD, PhD"`, from a fixed list), and a subject number under a name that is only a study word and
`TOKEN`, when it is written as that word or one letter and a number (`SUBJECT_TOKEN=SUBJ-0042`).
Anything else under such a name is withheld. Quoted text under a name that is exactly `TOKEN` passes
when it is a word, a phrase, a term such as `interleukin-6`, a date or a dose, because tables of
clinical text name a column so. A `password` in lower or title case keeps a value that is a word, a
reference, a placeholder, a file name or a sentence. The paired tests are
`study_data_and_code_pass_untouched` and `secrets_in_the_shapes_research_code_uses_are_withheld`; the
strings of a structured result are read by the same names
(`a_structured_result_loses_the_same_values`).

It runs inside the future `dispatch_tool_call` returns, so the agent loop, the Claude Code and
Codex tool bridge (whose results never pass the agent loop's own output guardrail),
`POST /agent/call_tool` and code execution's sub-calls all receive the redacted result. The served
page's `/headless/fs/read` and `/headless/fs/artifact` pass the text they return through the same
`redact_text`: a file's text and the text extracted from an Office document. A document's own
bytes and an image are returned as they are. Errors are
redacted as well: a failing tool can include command output in its error. A redacted
result carries `_meta.biorouterSecretRedaction` (`{count, kinds}`); the agent loop turns that into
a `[BIOROUTER GUARDRAIL]` line above the untrusted-data frame, and the daemon logs a warning that
names the tool and the kinds — never a value. There is no switch.

A result that was JSON is still JSON after its secrets are withheld. The quotes around a value stay in
place, whatever the case of the name (`{"DB_PASSWORD":"[REDACTED:secret-value]"}`), and so do an
escaped quote and the escaped line ends of a private key. The test is `every_json_result_still_parses`.

## Fields only a person fills in

The other half of keeping secrets from a model is not letting it type into, read or picture a field
that holds one. One rule decides this for the [Biorouter Browser](../desktop-ui/built-in-browser.md#protected-fields-one-rule),
for [Biorouter Copilot](../extensions/built-in/computer-controller.md#protected-fields) and for the
questions Biorouter draws in a chat ([Asking](../a2ui/asking.md)). It looks at the kind of form first:

- **Any form.** A password input, a masked field, a field marked for a card, a one time code or the
  current password, and a field with its own show or hide button are protected.
- **A sign-in, sign-up or password form, a verification step and a payment form** fail closed. Every
  one-line box is protected unless it is plainly something else, such as a user name or an amount.
- **Every other form** is for data entry. A field is protected only when its visible name as a whole
  asks for a secret. A form that orders laboratory tests, registers a sample or records a two-factor
  design is one of these.

A desktop app tells the system which of its boxes is the password box. So when Copilot reads a window
that has one, the kind of window alone does not protect another box whose name says that it is for
something else: "Service name", "Type" and "Project code" beside "Password" can be filled in, in a sign-in
window too. A box without a name of its own, or with one that does not say what it is for ("Code", "Again",
"Enter the number"), is still judged by the kind of window. So is every box of a window that reports no
password box, because the password may be shown there as text. Every other reason holds as before: a name
that asks for a secret ("New password" shown as text), card details beside a card number, a show or hide
button, and a password that is shown as text now. The browser does not read a page this way.

A question drawn in a chat has no form around it to go by, and its answer is kept in the chat, so the
words are stricter there. "Study PIN" and "Participant PIN" are ordinary fields of a page, where they are
study numbers, and are refused in a drawn question. So is asking for a secret in a longer sentence ("Can I
have your password so I can sign in?"), which counts on a page too. A question about habits ("How often
do you change your password?") is ordinary on a page and refused in a chat. The list of English words
that decided there until 1.96.1 still holds, with no exceptions, so harmless study questions such as "Pin
site infection" and "Password policy" stay refused in a chat. The refusal names the question, so the agent
can word it differently or ask the rest.

### How the protected field rule was measured

Until 1.96.1 the browser went by the marks on a field alone: a password input, or `autocomplete` with
a password, a one time code or a card in it. REDCap writes `autocomplete="new-password"` on every text
box, so every text box of such a form was refused. On 2026-12-22 the rule of commit `ad443c440` and the
rule now were asked the same questions on the same pages in headless Chromium. The questions and pages
are invented.

| Asked | Set | Before | Now |
|---|---|---|---|
| Study questions refused, with REDCap's attributes, in forms of 1, 2, 3, 8 and 40 boxes | Kept, 562 questions (553 different ones) | 17,984 of 17,984 | 0 of 17,984 |
| | Second, 200 questions | 6,400 of 6,400 | 32 of 6,400 |
| Text boxes that ask for a secret and were missed, without a mark | Kept, 486 labels in 66 kinds of page | 486 | 0 |
| | Second, 140 labels in 30 kinds of page | 140 | 1 |
| The same boxes, marked `new-password` | Kept | 0 | 0 |
| | Second | 0 | 1 |

How to read it:

- **Neither set is a clean test.** The rule was corrected with both, and the kept set has almost all of
  the second in it. On its first run over the second set the rule refused 388 of 6,400 and missed 16 of
  140 labels. Expect something between those figures and the ones above on pages nobody has tried.
- **The boxes without a mark are plain text boxes on purpose.** The old rule knew no words, so it could
  not find one of them. Password inputs were never missed, before or now.
- **All 32 refusals are one question**, "Recovery phrase of the breathing test", under each program
  name.
- **The one label missed is "Publishable key"**, a key made to be public.
- **The marks the old rule went by were checked one by one.** On every page of both sets, a password
  input, `current-password`, `one-time-code` and each card mark give the same answer as before. One
  case outside the sets differs by design: a user name box that a page marks `current-password` beside
  its password box is no longer protected.
- **A third set holds pages that only look like one of the three forms**, and pages that are one without
  the usual words: a laboratory order under **Place order**, a two-factor design, a sample to register, a
  long sign-in. The rule was written with it. Of 926 boxes in the first kind, 920 were judged wrongly
  before and none is now. Of 259 boxes in the second, 37 were before and none is now.

The sets hold wordings somebody thought of. So the names of 24 secrets were also put together with 23
beginnings and 85 endings, 46,920 labels for each kind of form, all marked `new-password` and so all
protected before. Most of them are odd, and many only speak of a secret, so these counts are no rate of
errors. They show where the new rule lets go:

| Form | Left alone now | What they are |
|---|---|---|
| Sign-in form, code step | 72 | "Time to enter your password or email" and the like |
| Payment form | 64 | The same |
| Data entry form | 14,658 | More than half begin with "Last time", "Duration" and other words for when or how long. The rest are two things in one label ("PIN and date"), "history", "count" or "hours" after the name, "CVC" (a catheter), and a PIN, a code or a card number with words the rule does not know as a note ("PIN last 4 digits") |
| Question drawn in a chat | 0 of the 35,190 refused before | Nothing. Another 8,463 are refused only now |

This is how "Password (change it after login)" and "PIN sent to your phone" were found, which both sets
had missed.

The words were also put to the questions Biorouter draws as they are written in the sets and in
`cases.json`, last on 2026-12-23. Of 543 labels that ask for a secret, 300 were refused before and 490
are now. Of the 702 other labels, study questions and names that the rule for a page leaves alone, 134
were refused before and 141 are now: the same 134, and seven questions about habits in Spanish, French,
German and Portuguese, which the old list could not read. `cases.json` holds many of them on purpose. Of
the 553 different study questions of the kept set, 54 were refused before and 61 are now.

One test in TypeScript and one in Rust check that every question the old list refuses is refused, with no
exceptions. Each holds the list as it was in a copy of its own, and asks it of the words in `corpus.json`
and `cases.json` and of over 100,000 put together from the list.

The kept set is `corpus.json` in `crates/biorouter-mcp/src/protected_fields/`, without the breathing test
and "Publishable key". Beside it, `cases.json` has the answers for single labels, forms and pages. The
tests ask them of different readers:

| Data | Asked of |
|---|---|
| Study questions of `corpus.json` | The browser's rule in Node and in headless Chromium, and the Rust rule Copilot uses |
| Pages of `corpus.json` that ask for a secret | The browser's rule in headless Chromium only |
| Words and forms of `cases.json` | The TypeScript rule and the Rust rule |
| Pages of `cases.json` | The TypeScript rule only |

## Known gaps

This is a safety net against mistakes and against a cooperative model being steered, not a
boundary against a determined adversary — the same ruling that governs
[privacy tiers](privacy-tiers.md).

- **A `client_secret`, `access_token`, `refresh_token` or `id_token` in lower or mixed case** is
  still shown when its value is under 20 characters, or has no capital, no small letter or no digit,
  as a key of only hex digits has. In JSON the three tokens are withheld from 40 characters whatever
  they are made of. What such OAuth fields show was decided on its own
  (`oauth_shaped_values_main_shows_pass_untouched`).
- **A password, passphrase, API key or private key in lower or title case that does not look
  generated** is still shown, because code and prose say it in the same shape: one under 8
  characters (`password: hunter2`), without a digit (`Password: correct horse`), with a space, with a
  word such as "test", "key" or "pass" in it, or without quotes and made of only two kinds of
  characters (`password: zebra-41` has three, `password: zebra4141` two).
- **Other names** are not read: `auth`, and `pwd` outside a connection string, in any case; and
  `secret`, `passcode`, `credentials` and `token` in lower or title case, unless a `token` is a
  REDCap one in capitals.
- **A secret told in a sentence** ("the password is …") is not read in a tool result. A bug report
  leaves it out ([Reporting a bug](../agent-loop/bug-reporting.md)).
- **A protected field** can still be missed. A field marked `new-password` whose visible name Biorouter
  does not know as a secret is taken for an ordinary one in a data entry form, because that is how
  REDCap marks every box. A form with an email box and **Sign in** but no password box that asks more
  than three things the rule cannot place is judged as data entry. In a longer form with one password box,
  the other boxes are judged by their own names. A text area is protected only when its own name asks for
  a secret, in a sign-in form too. In a desktop window with a hidden password box, Copilot takes a second
  password or a one time code shown as text for an ordinary box when its name does not say so in words the
  rule knows ("Duo code").
  In a data entry form, a question of five words or more that names a secret only as its subject ("Which
  password did you use for the portal last year?") is ordinary, also when the study asks it to check who
  somebody is. In a chat,
  vague labels such as "Code", "Card" and "Enter the 6-digit code" are drawn as questions, as before. The
  other way round, "Recovery phrase of the breathing test" is refused, and so is a surgical pin written in
  capitals ("Tibial PIN"), because a name that ends in "PIN" is read as asking for one. "Pin type 1 or 2"
  and "Pin type No. 2" are refused too, though "Pin type 2" is an ordinary field of a page. A page headed
  "New participant PIN" or "NEW PIN SITE" can be taken for a password form when it asks only a few things.
  Up to three boxes whose names the rule cannot place are then protected, also when the name is clear to a
  person ("Pain score", "Quality"). A chat cannot draw a survey about passwords or PINs as a form: "How
  often do you change your password?" is refused there, and so is a question that only sounds like it ("Is
  there a family secret you never told?") or names a surgical pin or a study card ("Pin site infection",
  "Study card number"). The agent can ask such a question in words. The browser's own limits are listed in
  [Protected fields, one rule](../desktop-ui/built-in-browser.md#protected-fields-one-rule).
- **An array assignment** (`A=(~/.aws/cred*)`, then `cat "$A"`) is not read as one. Its
  parentheses are read as a zsh glob qualifier and dropped, so the elements are never judged,
  though bash and zsh glob them and `$A` names the first. Found by reading on 2026-12-03, not yet
  fixed.
- **A path a program assembles while it runs** — `python -c` joining `".aws"` and
  `"credentials"`, base64, a script written a turn earlier — is invisible to a text scan. Only
  the output redaction stands behind it, and only for the formats above.
- **A path inside a custom figure's script** is judged only as a word with a separator, so one
  joined to other code with no space (`load("configuration/.env")`) is usually not seen, unless it
  goes through a hidden folder or file directly inside a home folder. The script runs in a sandboxed
  page with no file access, so such a path opens nothing; see "What is judged inside a figure's
  script" above. Every text argument is read the same way, and a file written from one can be run
  later. A protected name with a space in it (`Login Data`) is not seen inside a longer text.
- **Recursive readers of the home folder or above, or of a store this list does not name**
  (`grep -r … ~`, `tar c ~`, `cp -r ~ /backup`, a project's `.env` under `grep -r . .`, a folder
  with only a `*.pem`) are not refused by the argument scan; refusing every recursive command in
  a folder holding a `.env` would refuse ordinary work. Since 2026-11-28 a folder below the home
  folder that holds a named store is refused (above). What such a read prints passes the output
  redaction, and an encoded or transformed copy defeats it: `base64`, `xxd`, `gzip`, `jq -r .key`
  (a bare 64-digit hex line), or a copy made first and read later. A `find` without `-exec` whose
  names go to `xargs cat`, or whose output is a command's words (`cat $(find DIR -type f)`), is
  not refused either, because the names are only known when it runs; nor is a `find` from the home
  folder whose `-name` picks a store's folder (`find ~ -maxdepth 1 -name .aws -exec tar cf - {}
  \;`). Readers and options this list does not name are not refused: `git grep` and `git add` of
  a folder outside the repository (which git refuses anyway), `tar -T LIST` and `zip -@` (names
  read from a file or stdin), `fd --base-directory DIR`, `bwrap`'s bind options, which take two
  values, and a recursive reader started from code.
- **A `curl` glob past the budget** with a `..` in one of its items
  (`file:///…/{x0,…,x69,../.netrc}`) is judged as a part that cannot be known, which does not refuse
  it when the folder it stands in holds no secret; a shell brace of the same size
  (`cat …/{x0,…,x69,../.netrc}`) is judged the same way.
- **Interpreter code that names a file in some other way** is not judged as a path: a path
  joined while it runs, a string in a script file, or an interpreter the list above does not
  name. A here-document read with `python3 -` is covered by the here-document reading.
- **Formats the redactor does not know** — a password in a file with no recognisable shape —
  pass through. That is why the stores holding such passwords are named on the floor instead; a
  store it does not name (a tool's own token file under another name) is not protected.
- **Live shell output** streamed to the desktop as progress notifications is not redacted. It
  reaches only the user's own screen; the model receives the final, redacted result.
- **Images are not redacted.** `redact_call_tool_result` handles text parts and text resources
  only; every other content kind falls through untouched. A Biorouter Copilot `screen_capture` or
  `get_app_state` screenshot therefore reaches the model as it was taken, so a credential visible
  in a terminal or an editor is not withheld. The per-request Biorouter Copilot approval is the only
  control there.
- **A file written by a here-document or a `text_editor` write and run later** is beyond the
  check, as any script written earlier is. A data body is still held to the floor (above), but a
  path in it whose end only *could* name a secret, such as `cd "$(…)"` followed by
  `cat credentials`, is let through when the body only writes a file.
- **The deny set is editable by the agent**: a negation written into `.biorouterignore` reopens a
  file, as it always could.
- **Secret readers started from code, or named at run time**, are not refused: `ps` or `security`
  as a list handed to `subprocess.run([...])`, a credential or an environment read through a
  library (`keyring.get_password` in `python -c` or a script, `psutil.Process(pid).environ()`,
  PowerShell's credential cmdlets), a password manager's own command line (`op`, `bw`, `pass`), a
  program name or option word assembled while the command runs (`$(echo secret-tool) lookup …`),
  a reader copied or linked under another name (`cp /usr/bin/security /tmp/sec; /tmp/sec
  find-generic-password`), and a script a shell reads from anything but `echo`, `printf` or
  `print` (`cat script | sh`, `curl … | sh`, `bash <(curl …)`). Runners and wrappers the tables do
  not know are not followed: `bwrap`, `tmux send-keys` and `screen -X stuff` (which type into a
  shell), `at`, `batch` and `crontab` (which run a command later), `lldb PROGRAM -- ARGS` (the
  program before `--`), and `ssh` to another host, whose environment is that host's. `ps` whose
  environment option comes only from what `xargs`, `find` or `fd` supply is refused only when it
  has no word of its own (`echo eww | xargs ps`), not when it has one (`echo eww | xargs ps -p 1`).
  `launchctl procinfo` and `launchctl print` may show a process's environment on macOS; that has
  not been confirmed, and they are not refused. A `ps eww` listing such a command prints still
  passes the `NAME=value` redaction, and `psutil`'s dict is read as Python's dict repr.
- **Declared rows reach a running process only by adding** (OP-P0-03). A row a later document
  drops keeps applying in the daemon until it restarts, and a built-in extension's subprocess
  holds only the rows it started with, so a row loaded after it started reaches its own checks at
  its next start; the daemon's dispatch scan sees every load. A row's `token_commands` refuse
  nothing.
- **A value in a `ps eww` listing is cut at a space or punctuation**, and what is left of it is
  not withheld when it is shorter than eight characters (`DB_PASSWORD=Pa55;word` passes whole),
  because nothing marks where a value in such a listing ends; only text with NULs
  (`/proc/*/environ`) has values that run to their end.
- **A review link split across arguments or with an encoded parameter name** is not refused:
  `curl -G https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi -d acc=GSE1 -d token=…` and
  `&%74oken=…`, because the patterns need the host and the token in one string. A token printed
  in one URL is still withheld from the output.
- **An extension's helper app started in a way the scan cannot read** is not refused: a copy made
  some other way (an archive with `tar` or `zip`, a copy in another language) or of a folder above
  the extensions folder (the config folder or the home folder, as a backup copies them) and
  started from the copy, a copy whose source the command only learns when it runs
  (`find … -exec cp {} …`, `xargs cp`), a program path whose start is only known when the command
  runs (`"$(…)"/Contents/MacOS/…`), a program a script in another language starts (`subprocess.run([...])`), or a launch
  through some other service (`launchctl`). The operating system's own grant still decides what
  the app may do.
- **Windows shells**: `\` is read as a path separator (not a POSIX escape), so a native
  `C:\Users\…\.aws\credentials`, bare, quoted, or after `cd`, is resolved and matched, and since
  2026-12-05 so is one inside a non-shell **code literal** (`python -c "open(r'C:\…')"`). What is
  *not* modelled is PowerShell's own `$env:` expansion and `Set-Location`, and a code literal
  that reads as an escape rather than a path: one name after a single `\` (`\.env`, the root of
  the current drive) or a one-letter part (`\d\.env`). The output redactor is the backstop for
  that residue: it withholds the credential bytes from the result whatever the path spelling.

- **The screen, front app and fake input rule reads only what a command says** (wave 1e). It does
  not refuse a word a program builds while it runs (string joins, base64, PowerShell's
  `-EncodedCommand`), a program word from a command substitution (`$(which screencapture)`) or a
  renamed copy, text under a tool argument of any other name whose first line that decides
  anything is prose ("Here is the fix:" then code), a bare command line there with no shell word
  (`scrot a.png` or `xdotool key a` under `run`, `steps` or `lines`, which reads the same as a
  search for the tool or a list of packages), a shell script whose every line takes a shape a
  sentence also takes (a `for` loop with `do` on its own line), a program in a field whose name
  says neither program nor command (`{"tool": "screencapture", "args": […]}`, which reads the
  same as a package record), a run call no list names (a library's own wrapper around
  `subprocess`), code after a first line that reads as a sentence, a heading of more than one
  word included ("Steps to reproduce" then `pyautogui.click()`), code whose first call goes on as
  a sentence (`pyautogui.click() and then it hangs`), a program a variable gets in a way the reading does not follow (joined from parts, or
  passed through a second variable), a program named in a string of an array that does not start
  as code (a notebook cell whose call spans two `source` lines), text encoded any other way than
  as JSON (base64, `\x69mport` escapes), code under `text`, `content`, `value`, `file_text`, `new_str` or
  `old_str`, which are read as text a tool writes or types, `cat shot.py | python3` (only `echo`, `printf` and `print` are read as printed text), macOS
  `shortcuts run` and `automator`, a compiled program, `npm run`, `make` and
  `python -m localmodule`, `ffmpeg -f avfoundation` written as a Python list, a command run on
  another machine over `ssh`, a script file with neither a script's extension nor a `#!` line
  (`python3 shot`), a script past its first MiB or past the 16th in one command, and a
  named app's own Apple Events (`tell application "Safari" to get URL of front window`, which macOS
  asks the person about once per app). Nor does it refuse a desktop program written in capitals
  inside code (`os.system('SCREENCAPTURE -x a.png')`, which a Mac's disk finds anyway), code
  under another name whose first line opens with a capitalized word (VB.NET's `Imports`, VBA's
  `SendKeys "a"`, a batch file's `START /B`), or inline code handed to a reader the list does not
  name (`Rscript -e`, `deno eval` or `bash -c` under an ordinary name).
  A non-empty quoted title before `start`'s program is read as
  the program. Some text is refused although nothing would run: a comment or printed string that
  names an interface (`print("xdotool")`, `# don't use pyautogui`), a here-document body such as a
  `git commit -F - <<'EOF'` message that names an interface, a setup script that installs
  `pyautogui`, a diagram passed as `code` or a shell script passed as `script` that names one,
  and code or a shell script under any other name that names one as data (an A2UI Express table
  listing `pyautogui`), or a message under such a name that takes a code shape: a call followed
  by ` -- ` used as a dash (`pyautogui.click() -- not working`), an AppleScript line written
  capitalized (`Tell application "System Events" is blocked?`), or a code example after a
  heading of one word ("Note", then `import pyautogui`).
  A program's name in lower case where a command could start is read as one, even in prose
  (`print('grim')`, `# needs xdotool; grim too`), and a command that names a script it runs a
  second time is judged as a whole, so another word in it can refuse the run
  (`grep pyautogui x.py > x.py.log; python3 x.py`).
  Rewording, `git commit -m` or a `text_editor` write is the way around. Commands Biorouter runs
  from configuration rather than from a tool call's arguments (a workflow's retry checks and
  `on_failure`, the done gate's checks, `crates/biorouter/src/agents/retry.rs:457`) are not read
  by the guard when they run, this rule included.

## Tests

```bash
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- secret_guard h1_ bb_23_ extension
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --test developer_guard_execution
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- secret_output extension_manager guardrails::tool_output
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- protected_fields a2ui computer_use
(cd ui/desktop && npx vitest run src/browser/agent src/a2ui)
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- op_p0_03_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- secret_guard::declared brief1_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- marketplace_declarations
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --lib -- crew::local_files
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --lib -- routes::shell
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib issue522
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --test developer_guard_execution issue522
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --features local-dictation --lib issue522
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib figure_script_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib editor_file_text_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib g2_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- secret_guard::desktop desktop_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- desktop_rule_holds_at_dispatch the_secret_guard_refuses_desktop_control copilot_arguments_are_read_as_text
```

The desktop tables (`desktop_refused_commands` and `desktop_ordinary_commands` in `h1_fixtures`,
`crates/biorouter-mcp/src/secret_guard.rs:3584` and `:3846`) run every row through the dispatch
scan, the Developer shell's own check, and the resolver as a unix host and as a Windows host. A row
in POSIX syntax that PowerShell and cmd do not run (`sh -c '…'`, a here-document) is asserted on a
unix host and its Windows verdict is recorded; a program written as a Windows path with `\` is
asserted on a Windows host. The door tests reach the refusal through the `shell` tool in the
foreground and as a background job, through the dispatch scan for `compute_run`, `compute_python`
and `developer__shell`, through a script's nested `shell()`, and through a Crew request
(`desktop_developer_shell_refuses_and_allows`,
`crates/biorouter-mcp/src/developer/rmcp_developer.rs:4159`; `desktop_rule_holds_at_dispatch`,
`crates/biorouter/src/agents/extension_manager_free_text_tests.rs:460`;
`the_secret_guard_refuses_desktop_control_in_a_crew_request`,
`crates/biorouter/src/crew/server_access_tests.rs:681`). No test runs a desktop command: the guard
is handed the text, and a call that would run is made only with a program no test host has
installed.

Two of the tests on tool arguments under other names judge every row through the dispatch scan as
a unix host and as a Windows host on any machine (`find_denied_access_as_host`,
`crates/biorouter-mcp/src/secret_guard.rs:792`), so an answer only `test (windows-latest)` would
give shows on a Mac too: `desktop_rule_judges_values_the_second_review_found` (`:4847`) and
`desktop_rule_reads_a_script_both_ways_on_a_windows_host` (`:4958`). The second holds the Windows
reading of a script. A `#!` line naming a shell, then `cd \`, then `scrot a.png`,
`nircmd.exe savescreenshot a.png` or `xdotool key a` (a review's bypass of a version that took
the `#!` line at its word on Windows) is refused on a Windows host and allowed on a unix host,
whose shells join the lines. The setup script CI run 50563007751 refused on Windows only
(`apt-get install -y \` then `  xdotool \`) is refused on a Windows host, `#!` line or not, and
allowed on a unix host. An install with its package names on one line, or with no line that
reads as a shell script's, is allowed on both.

The H1 tables run every measured spelling — and the families around them — against a throwaway
HOME holding made-up credentials, through the dispatch scan, through the resolver alone, through
`developer__shell`'s own check. The `q4_56_` tests hold the seven long-tail stores to the floor by
name, by case and through the H1 spellings (`~`, `$HOME`, a glob, `cd`, `bash -c`,
`find -name`), keep their neighbours readable, and prove a negation still reopens one;
`crew::local_files` holds Crew's registration to the same floor, and `routes::shell` holds the
served page's two file routes to it and to the redaction. The `issue546_` tests (in
`secret_guard.rs`, `secret_guard/lex.rs` and the `developer_guard_execution` integration binary)
hold the here-document rules: the four quoted delimiters as data on both hosts, every form that is
not a plain file write, links, spellings and budgets inside data bodies, and the real shell ending
each body where the guard does. The `g2_` tests in `secret_guard.rs` hold the looks beside a data
write: round 1's two writes that listed or counted their files as data, its brace-limit write
still refused, every listed look on both hosts, every look that could reach more than the written
file keeping the script reading, a real credential read refused beside a plain body, and the
refusal naming the data form. The `editor_file_text_` tests (in
`extension_manager_free_text_tests.rs`) send round 1's nine refused `text_editor` writes
directly and from `execute_code` and see them reach the tool unchanged, show the same texts
refused when read as a path, keep a protected path, a `file:` URL or a reviewer link in the text
refused, keep `path`, `file_path`, `command` and what the shell runs judged as before, and hold
every lookalike or other extension's `text_editor` to the same answers.
The `text_argument_tests` in `secret_guard.rs` write one real file of each common kind under every
text name, refuse each once a protected path is put in it, and hold the argument names, the
refusal's wording and the time a long argument takes. The `issue522` tests hold the
templates open through both guard constructors, the resolver and the real Developer tools, keep
their symlinked, globbed and differently named neighbours refused, and, at the dispatch boundary,
admit the Todo and `execute_code` free text while every other field, lookalike client and
Compute's `code` stay refused. The `figure_script_` tests draw a custom figure directly, in a
report, from a script, inside each envelope the server unwraps and through `ui_figure`, and keep
the rest refused: a protected path, `file:` URL or reviewer link in the figure's script, a command
beside it, every other kind and every other kind's panel with the same payload, a kind given only
by an id, a forged `stored`, the `javascript` spelling, the same field of any other tool, an
outside server under the same name, a server of any other type injected as `appcontrol`, and the
developer shell. One of them holds the guard's copy of the server's `normalize_tool_name` to the
server's own, letter for letter and by what the server draws for thirty spellings. `bb_23_` runs the Chrome key helper's
spellings through the dispatch scan, `developer__shell`'s check and the code scan, and keeps a
search for the helper's name allowed. `an_extensions_helper_app_is_never_started_from_a_shell`
starts a fake extension's helper app in every spelling above, behind every wrapper and its option
values, and keeps reading, listing and inspecting it allowed;
`copying_or_linking_an_extensions_helper_app_is_refused` copies, moves and links it and keeps
copying its `Info.plist`, or anything into the folder, allowed;
`opening_inside_an_extensions_bundle_refuses_only_what_starts` keeps `open -R`, `open -e` and
`open -a TextEdit` on its files allowed; `the_extensions_folder_follows_biorouter_path_root`
holds the folder to `BIOROUTER_PATH_ROOT` and the platform folder. The `h1_op_p0_03a_` tests run
the `file:` URL spellings, the readers refused by what they run, the recursive readers, the review
links and the user-action key through the dispatch scan, the resolver alone and
`developer__shell`'s check, the `round2` tables holding the spellings the second review round
found, beside the ordinary commands near each that must stay allowed; the `op_p0_03a_` tests in
`secret_output.rs` hold the redaction's new shapes. The `op_p0_03_` tests (OP-P0-03,
`op_p0_03_account_tests` in `secret_guard.rs`) run against invented declared rows: each store on
the floor by name before it exists, as spelled and in lower and upper case, below the project
too, with its neighbours readable; the recursive readers above each store, the glob reads of a
store's folder and `main`'s secret readers given their arguments in a variable the shell splits,
through the dispatch scan and the resolver alone, beside the ordinary commands near each; a
recursive read of each store's top folder with that store alone in HOME, and of the stores
`XDG_CONFIG_HOME` and `APPDATA` put outside HOME; and each field of a split word judged as a path
(`op_p0_03_split_words_are_judged_field_by_field` beside
`op_p0_03_split_word_ordinary_commands_are_not_refused`, and
`op_p0_03_a_split_word_refusal_names_the_field`). `op_p0_03_main_parity_tests` holds what `main`
allows to stay allowed: the status and print commands of invented cloud and code-host command
lines shaped like real ones, their sign-in files, words split at a separator the guard cannot
know or past the field cap, and words holding a separator the command wrote itself, a quoted
`for` variable among them; and
`oauth_shaped_values_main_shows_pass_untouched` in `secret_output.rs` holds the redaction to
`main`'s shapes. `a_substitution_knows_whether_it_is_quoted` in `lex.rs` holds the lexer to
marking a substitution in double quotes. The shared H1 tables gain a direct read of each
declared store and its neighbours, so
`developer__shell`'s check runs them too. A fake `proc` folder under the fake HOME stands
in for Linux's, so a glob over it is tested on every host. The fake key material is
assembled at run time so no key-shaped literal sits in the source. None of the tests reads the
real `~/.aws`, `~/.ssh` or `~/.config/biorouter`.

The declared credential rows are tested with invented ids, as the account tables above are, which
the fixtures declare with `declare_credentials`, as the daemon declares a live load.
`brief1_declared_credentials_tests` in `secret_guard.rs` holds a declared store refused in every
spelling, the floor holding with no declarations, every store of the embedded copy refused in a
process that declared nothing (the test reads the rows and names none), a live row reaching a
guard already cached for a folder, a row below the declarations floor never declared, and no
tool or vendor name in any `.rs` file of the guard, `declared/` included: the names its declared
rows moved out of it and the command line tools whose stores the reshape dropped, read from
`secret_guard/declared/names_kept_out_of_source.json` so the test names none of them.
`secret_guard/declared/tests.rs` holds the shared case tables, the example path a test derives
from a glob, a row's round trip through its document form and the set at first use.
`secret_guard/declared/moved_entries_tests.rs` holds the embedded copy to the three entries the
guard compiled in before, refusing every path, command and `file:` URL `main`'s tests listed for
them and leaving their neighbours readable, at first use and with nothing declared; it reads
those entries from `moved_entries_cases.json` beside it and names none.
`main_s_moved_entries_are_never_exported` in `agent_drafter/export.rs` reads the same file and
holds the export to them: their records and stores are never exported and their neighbours are. The
`marketplace_declarations` tests in `crates/biorouter` hold a row absent from the embedded copy
arriving from the live document and every embedded store refused after a load.
`a_value_copied_from_a_for_variable_keeps_its_glob` holds a `for` variable's pattern live through
a copy, beside the ordinary H1 row `F=cred*; cd ~/.aws; cat "$F"`.

## Related documentation

- [Privacy tiers](privacy-tiers.md) — the tier barrier this floor sits beside, and the
  safety-not-security ruling both follow
- [Secret storage](secret-storage.md) — where the provider keys the redaction recognises are kept
- [Permission modes](permission-modes.md) — why no mode, Autonomous included, opens this floor
