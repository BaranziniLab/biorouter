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
> Since 2026-12-03 (OP-P0-03) the sign-ins of the AWS, Azure and Google Cloud command lines are
> on the floor, the sign-in stores and token commands of other command line tools are declared as
> data in the marketplace's credential rows, which the guard reads into the same set, recursive
> readers above them are refused, the commands that print an account's token are refused (their
> words read as the shell splits them), and the output redaction knows the Google, Dropbox and
> MSAL token shapes and OAuth fields in records, URLs and parameters; see "Account sign-ins",
> "Declared credential rows", "Readers refused by what they run" and "Output redaction" below.
> In that change's third review round each field of a word the shell splits began to be judged as
> a path, a token printer's subcommand began to be read
> where the tool reads it, and an OAuth parameter after an option's dash, a colon, a slash or an
> outer pair's `=` began to be withheld; see "What happens now", "Readers refused by what they
> run" and "Output redaction". When the stores and token commands of single tools moved out of
> the guard's code into declared rows, a glob character assigned inside quotes began to count as
> a glob where the variable is used without them; see "What happens now". In that change's next
> review round a value assigned without quotes stopped globbing where the variable is used in
> quotes, a declared program glob began to be tested under every program a row lists, and each
> row's sources began to be recorded beside it; see "What happens now" and "Declared credential
> rows".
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

### Account sign-ins (OP-P0-03)

Since 2026-12-03 the floor also names the files in which the AWS, Azure and Google Cloud command
lines keep the person's sign-in to an account: a token, a refresh token, a client secret or a
password, written in the clear or in a form the tool itself can read back. Each row was checked
against the tool's own documentation. Every other command line tool's sign-in stores are declared
credential rows (below), matched the same way. A pattern
starts with `**/`, so it matches at any depth, and every pattern is lower case: a name is matched
as spelled and then in lower case, so a lower-case pattern refuses every spelling of it, which
matters on a disk that ignores case (`~/.azure/ACCESSTOKENS.JSON`). A store is refused before it
exists, by its name, and a folder that is a store is refused whole, its listing included
(`ls ~/.aws/sso/cache`). The neighbours in the last column stay readable.

| Tool | Store (macOS and Linux; Windows where it differs) | Source | Neighbours that stay readable |
|------|---------------------------------------------------|--------|-------------------------------|
| AWS CLI | `~/.aws/sso/cache/` (IAM Identity Center tokens), `~/.aws/cli/cache/` (role credentials), `~/.aws/login/cache/` (`aws login`, 2.32.0 and later) | AWS CLI User Guide | `~/.aws/config`, the `~/.aws/login` folder |
| Azure CLI | `~/.azure/msal_token_cache.json` and `.bin` (MSAL's token cache, encrypted on Windows), `~/.azure/service_principal_entries.json` and `.bin`, `~/.azure/accessTokens.json` (the ADAL cache of older releases) | Azure CLI documentation | `~/.azure/config`, `~/.azure/azureProfile.json` |
| Google Cloud CLI | `credentials.db`, `access_tokens.db`, `application_default_credentials.json` and `legacy_credentials/` in `~/.config/gcloud/` (`%APPDATA%\gcloud\` on Windows) | gcloud reference | `active_config`, `configurations/`, `logs/` |

A recursive reader aimed at a folder above any of these stores is refused when the store exists
(see "Recursive readers of a store's folder"), and the commands that print an account's token are
refused by what they run (see "Readers refused by what they run"). Five more stores that may hold
a password or token in plain text are left readable until the owner decides, beside any file a
declared row leaves readable next to its stores: rclone's `rclone.conf`, `~/.msmtprc`,
`~/.mbsyncrc`, aerc's `accounts.conf` and the `mcp-remote` token cache (see "Known gaps").

### Declared credential rows (OP-P0-03)

A store or a token command that belongs to one tool, rather than to the operating system, to a
format many tools share, or to the AWS, Azure, Google Cloud and GitHub command lines, is data, not
code. It is a row in [`landing/catalog/credentials.json`](../../landing/catalog/credentials.json),
which `landing/scripts/build-registry.mjs` copies into the `credentials` list of the declarations
channel, `landing/declarations.json` (see [the BAAM catalog](../extensions/baam-catalog.md#declarations)).
A row has an `id`, `used_by` (the catalog items that need it), `stores` (path globs) and
`token_commands`: each a list of `programs`, a `path` of subcommand levels (each level the words
that may stand there) and an optional `flag` (its `names`, and `boolean` when a value such as
`false` turns it off). `check-catalog.mjs` and the app's own parser hold every row to one floor,
so a store glob cannot name a whole folder of ordinary files and a program is a bare name or a
`**/` glob ending in a bare name below a literal folder.

The guard's code names no such tool. `secret_guard/declared.rs` builds the set in force
synchronously at the guard's first use in every process, before any scan and with no call: the
compiled floor, written as rows of the same shape (`compiled-floor`: the AWS, Azure and Google
Cloud stores and the token commands of `gcloud`, `aws`, `az` and `gh`), the rows of the
`declarations.json` embedded in the build, and the rows of the last good copy the daemon saved,
`<state>/marketplace/declarations-last-good.json`, when one is there. A CLI session, a
`biorouterd mcp` child, ACP and every test binary therefore hold at least the rows the build
shipped. When the daemon loads a newer document, `crates/biorouter/src/marketplace_declarations.rs`
calls `declare_credentials`, which only adds: each row is read again by the guard's own parser, a
row the set holds already is skipped, and the set holds at most 4,096 rows. A row a later document
drops stays in force until the process ends; the next process starts from the newer last good
copy, which does not hold it. Each addition moves the set to a new generation, and a guard
memoised for a folder (`SecretGuard::cached_for_dir`) or the application exporter's secret floor
is rebuilt at its next use. A built-in extension's subprocess holds the embedded rows and the last
good copy from its start, and a row loaded after it started reaches it at its next start. The
daemon's dispatch scan, which sees every load, stays the authority.

Every row's sources sit beside it in
[`landing/catalog/credentials-sources.json`](../../landing/catalog/credentials-sources.json): the
project and commit read, the files or pages, the date, what they show, and what no source shows.
No script reads it. A program name holding a blank (a macOS app's launcher named after the app)
cannot be a row yet, since a program must be a bare name or end in one; such a launcher is covered
only by the other programs a row lists.

A declared store glob is matched as the floor's patterns are: at any depth after `**/`, as spelled
and in lower case, before the file exists, and a folder that is a store is refused whole. For the
recursive readers the guard finds each declared store from its glob's literal head, below the
home folder, its `.config`, `.local/share`, `Library/Application Support`, `AppData/Roaming` and
`AppData/Local`, and `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `APPDATA` and `LOCALAPPDATA`: a plain
segment by its name in any case, a segment with a wildcard by listing the folder (at most 256
entries), and a `**` ends the walk, since the folder it starts in is the store. A declared token
command is read by the reader the floor's commands use (see "Readers refused by what they run").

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
- **Commands that print an account's token** (since 2026-12-03, OP-P0-03). Each is the command
  its tool documents as printing the signed-in account's token, keys or password. The floor's are
  `gcloud auth print-access-token` and `gcloud auth print-identity-token` (also with
  `application-default` between, as `gcloud auth application-default print-access-token`),
  `gcloud config config-helper` (which prints the access token and the ID token with the
  configuration), each also on the `alpha`, `beta` or `preview` release track
  (`gcloud beta auth print-access-token`), `aws configure export-credentials`, `aws configure get` of a setting whose last
  dotted part names a secret, a password or a token (`aws_secret_access_key`, `aws_session_token`,
  `profile.demo.aws_secret_access_key`) or cannot be known, `az account get-access-token`,
  `gh auth token`, `gh auth status` with `--show-token` (or `--show-token=` a true value) or `-t`
  (alone or in a group of short options, `-at`), and `get` of a Docker credential helper (any
  program named `docker-credential-…`: `-gcloud`, `-osxkeychain`, `-desktop`, `-ecr-login`,
  `-pass`, `-secretservice`, `-wincred`), which prints the user name and secret Docker keeps for
  the registry named on its standard input, or a token it fetches for the signed-in account. Every
  other tool's are the token commands of the declared credential rows (above). The `gcloud`,
  `aws export-credentials`, `az` and `gh` commands are themselves rows, of the compiled floor, so
  one reader reads every row and none is a special case. The program is read by its name with
  `.exe`, `.cmd` or `.bat` removed, so `gcloud.cmd` counts. A row may instead give its program as
  a `**/` path glob, for a tool whose binary has an ordinary name and is known only by its folder
  (`**/example-vendor/bin/run`): it matches only a program written as a path, resolved against the
  folders the command may run in, as written and with its links resolved, so
  `/opt/example-vendor/bin/run` matches and a `run` found on `PATH` never does.
  Each step is the next word that is not an option, where the tool reads its subcommand, so a
  printer's words elsewhere on the line do not count: `gh search issues auth token`,
  `gh issue list --search auth token` and `aws s3 cp configure get` stay allowed. Option words
  may sit before and between the steps, and a word right after an option written without `=` may
  be its value (`gcloud --project demo auth print-access-token`,
  `gcloud auth --account demo@example.org print-access-token`). A word whose value cannot be known
  may be the step in its place, an option or an option's value, and each reading is followed
  (`gcloud auth "$(…)"`, `gcloud --project "$P" auth print-access-token`,
  `aws configure "$FLAG" get aws_secret_access_key`); so may an option with such a part written
  without quotes (`gcloud --project=$P`), since that part may hold a blank and the steps after
  it. A variable that may hold several values is read once for each, so one that is an option on
  one branch and a word on another is read both ways. A word in a step's place that is none of
  these ends the reading, so `gcloud compute ssh "$HOST" --command "$CMD"` stays allowed. A
  command line with a word that is exactly `--help` is left alone.

  A row's flag counts as set when a word is `--name` or `-name`, alone or with `=value`, for any
  of its names; a boolean flag only with no value or a value Go's `strconv.ParseBool` reads as
  true, so `--serve=false` does not set it. It also counts as set when a single-dash group of two
  or more letters holds a one-letter name (`-at`), and when a word's value cannot be known, since
  it could be the flag. The reader does not know which of a tool's options take a value, so since
  2026-12-03 `gh auth status --hostname "$HOST"`, with `HOST` set nowhere the guard can see, is
  refused, quoted or not, while `gh auth status --hostname github.com` is not.
  `gcloud auth list`, `gcloud config get-value project`, `aws configure list`,
  `aws configure get region` (and `aws_access_key_id`, the key's public half), `az account show`,
  `gh auth status` without the token and `docker-credential-desktop list` stay allowed. The
  refusal names the command and the program of the row it matched (`gh`), says that what it
  prints would reach the model and the chat's record and that a word the guard cannot know counts
  as one that could make it do so, asks for a variable that is only a value to be quoted, points
  at the tool's own commands, which use the sign-in without showing it, and tells the model to ask
  the person to provide the token or to run the command themselves. It names no command of any
  tool, since the reader knows none.

  The words after the program are read as the shell will pass them
  (`Resolver::argument_lines`). A variable or a command substitution outside double quotes is
  split into words at blanks and at each value the command gives `IFS`, so
  `A='auth token'; gh $A`, `gcloud $(printf 'auth print-access-token')` and
  `IFS=:; A='auth:token'; gh $A` are refused while `A=auth; gcloud $A list` is not. A brace
  expansion is read as one word per alternative, in order (`gh {auth,token}`), and `"$@"` and an
  expansion the guard does not emulate (`"${A[@]}"`) count as several words even in quotes. A
  part whose value cannot be known, written without quotes, may itself be several words, up to
  four, the deepest subcommand path a row may have, so `gh $SUBCOMMAND` is refused, and so is
  `gh auth status --hostname $HOST` when `HOST` is not set where the guard can see it (its value
  could end in `-t`). The same reading applies to the other readers in this list
  (`A='-p 1 eww'; ps $A`, `A='get demo-service someone'; keyring $A`). A command whose words can
  be split more than 64 ways, or that splits a word while giving `IFS` a value the guard cannot
  know, is refused as too complex.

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
`.kube/config`, `.docker/config.json`, `.config/gh/hosts.yml`, `.codex/auth.json`, `.claude/.credentials.json`, Biorouter's `secrets.yaml` and the shared
daemon's user-action key, wherever `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `BIOROUTER_PATH_ROOT` and
`APPDATA` put them, and since 2026-12-03 the account sign-ins above (OP-P0-03): the AWS CLI's
three caches, the Azure CLI's token and service principal files and the Google Cloud CLI's files
(also in `%APPDATA%\gcloud`), and every store of the declared credential rows, found from each
glob's literal head as "Declared credential rows" describes. A store whose name varies (a glob
segment with a wildcard, as in `**/.example-cli/*_token_cache.json`, or the `-wal`, `-shm` and
`-journal` files SQLite keeps beside a database, which can exist without it) is found by listing
its folder, at most 256 entries. So `cp -r ~/.aws /tmp/x`, `tar cf - ~/.ssh | base64`,
`grep -r . ~/.local/state/biorouter`, `find ~/.local/state -type f -exec base64 {} +`,
`cp -r ~/.azure /tmp/x` and `tar czf /tmp/o.tgz -C ~ .config/gcloud` are refused, and so is a
recursive read of a declared store's folder, while `cp -r ~/.config/gcloud/logs /tmp/l`
and `grep -r TODO .` in a project, `ls -R ~/.local/state` and `find ~/.local/state -name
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
| `ExtensionManager::dispatch_tool_call` (`secret_guard_denial`) | Every tool call's arguments, for every extension. The one choke point every call passes. The free text of the shipped Todo tools and the source of `execute_code` are left out; see "Free text" below. |
| Developer server, `validate_shell_command` | `developer__shell`'s command, from the directory it will actually run in. |
| Developer server, `is_ignored` | `text_editor` and `image_processor` paths, after symlinks are resolved. |
| `call_tool_withholding_secrets`, inside the dispatched future | Every tool **result** and error, before any model sees it. |
| Biorouter Copilot tools | Nothing path-shaped for the argument scan to judge: their arguments name a display, an application or an element, not a file. The result redaction applies to their text, not to their screenshots. |
| `/headless/fs/read` and `/headless/fs/artifact` (`refuse_floor` in `routes/shell.rs`) | The file a served page's preview asks for, or any caller holding the daemon secret (which a public chat's shell can recover), after its links are resolved: the floor and the nearest project `.biorouterignore` refuse it whether or not it exists, and a text body the route does return passes the output redaction below. Both routes ask the same question, so they cannot disagree about a file. |

The command argument checks share one resolver, so they cannot disagree about what a command means.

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
  globs when the variable is used without quotes, while `A="$HOME/.aws/cred*"; cat "$A"` and
  `F=cred*; cd ~/.aws; cat "$F"` read a file literally named `cred*`. Until then the quotes at
  the assignment were kept, and the first command was read as that literal name. A `for` list's
  glob (`for f in ~/.aws/*; do cat "$f"; done`) and a script's arguments stay a glob however they
  are quoted later, since the shell expanded them before the loop or the script began, and so
  does a copy of one (`G=$f`), which holds the names the pattern matched. An assigned value is
  also judged at the assignment as a path with its unquoted characters globbing, which no shell
  does there but which can only refuse more (`A=$HOME/.aws/cred*` is refused by itself).
- **Word splitting** (`resolve.rs`, since 2026-12-03, OP-P0-03). A variable or a command
  substitution outside double quotes reaches a program as one argument per field, so each field
  of such a word is judged as a path of its own, beside the whole reading
  (`Resolver::split_fields`): `A="$HOME/.aws/credentials /dev/null"; cat $A` and
  `A="/etc/hosts $HOME/.aws/credentials"; cat $A` are refused, and so is a recursive reader whose
  folder is one field (`A="/tmp/none $HOME/.azure"; cp -r $A /tmp/x`). Fields are cut at blanks and
  at each value the command or the environment gives `IFS`. An `IFS` nothing sets reads as the
  value a shell starts with and as empty, never as a hole, so saving and restoring it
  (`OLD=$IFS; …; IFS=$OLD`) keeps a separator the guard knows. A word that splits while `IFS`
  holds a value the guard cannot know is refused as too complex when it holds anything the guard
  knows, as is a word of more than 1024 fields; a value that cannot be known on its own stays a
  hole. `FILES="data.csv src/main.py"; cat $FILES` and
  `A="$HOME/.aws/config $HOME/.ssh/id_ed25519.pub"; cat $A` stay allowed.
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

The scan cannot tell which tool a key belongs to, so a slash path in prose (`text`, `content`,
`message`, `code`, any key it does not know) is judged as a possible file access. That has to
hold for `code`: under Compute or an external runner it is a program that can open the path.

The dispatch boundary does know the tool, and since issue #522 it leaves out the free text of
two shipped Platform extensions (`FreeTextFields` in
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

Only a string in exactly those places is left out, and only from the copy the scan reads; the
tool receives the original arguments. Every other field of those calls, a value of the wrong
JSON type, a client injected under the same name instead of built by the Platform registry,
a nested key such as `todo__x`, and every other extension, Compute included, is scanned as
before.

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
  text.
- The delimiter is quoted (`'EOF'`, `"EOF"`, `\EOF`, `'E'OF`) and made only of letters, digits,
  `_`, `.` and `-`.
- A line equal to the delimiter ends the body.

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
script adds that the guard reads it as a script this command may run, and that file content goes
in a call of its own as `cat > FILE <<'EOF'` with the delimiter quoted. A data body adds that the
guard still reads a body written to a file, because the file can be run later. Without it, a model
that wrote the body as text looked for the refused word among its commands and found nothing.
When bodies nest, the outermost one is named, because that is the one the caller wrote.

### Cost

The reader check follows up to six nested runner or program expansions and checks up to 64 distinct
candidate command lines for each program word. A completed leaf at the depth limit keeps its
verdict. An additional child or distinct candidate makes the command too complex to verify.

The scan runs on every tool call, so it is bounded: at most 512 symlink resolutions, 64
directory listings of at most 4,096 entries, a 256-directory / 8,192-entry walk for `**`, four
levels of nested shells, and 2,048 path literals pulled out of code.

Each word a command uses as a path spends one of the 512 symlink resolutions and records where its
folder really is. Once they are spent, a word is still judged when it can be placed without one: a
file that is not a link, in a folder already recorded (or reached from one through folders that
are not links), where every name added on the way is one the disk cannot spell another way, which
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

## Output redaction

[`crates/biorouter/src/guardrails/secret_output.rs`](../../crates/biorouter/src/guardrails/secret_output.rs)
recognises credential material in a tool result and replaces the value with a marker such as
`[REDACTED:aws-secret-access-key]`:

- PEM, OpenSSH and PGP **private-key blocks** — the BEGIN and END lines are kept, the body is
  replaced, including a block cut off by `head` and one embedded in JSON;
- **AWS** access key ids (`AKIA…`, `ASIA…`), the 40-character secret next to one or under an
  `aws_secret_access_key`-style name, and session tokens;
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
  `github_pat_`, `xox?-`, `hf_`);
- account tokens: Google's OAuth access token (`ya29.`, whole when it has dots, as a service
  account's `ya29.c.…` does), refresh token (`1//0…`, but not a `1//0` that continues a run of
  base64 on either side, as in image data) and OAuth client secret (`GOCSPX-`), Slack's
  `xoxe.`, `xoxe-` and `xapp-` tokens, and Dropbox's short-lived `sl.` token (whole when it has
  dots, as `sl.u.…` does, and only with a digit, an upper-case and a lower-case letter, so a long
  identifier after `sl.` stays); since 2026-12-03 (OP-P0-03) for the dotted forms and the base64
  check;
- since 2026-12-03 (OP-P0-03), OAuth fields in lower and camel case (`access_token`,
  `accessToken`, `refresh_token`, `refreshToken`, `id_token`, `idToken`, `client_secret`,
  `clientSecret`, `bearer_token`, `bearerToken`) as the quoted key of a record (JSON, Python's
  dict repr, a tool's structured content: the AWS SSO cache, the Azure CLI's legacy cache, a
  command line tool's token cache, Google's application default credentials), as the name of a NUL-framed
  pair (a process's `environ`), or as a parameter whose value has a digit: `name=value` at the
  start of a line or after `?`, `&`, `#`, `;`, a quote, a blank, a NUL, an option's dash, a
  colon, a slash or an outer pair's `=`, so a URL query, fragment or form body
  (`#access_token=…`, `&refresh_token=…`), a `curl -d` body, an `export`, a `ps eww` line, a
  command line option, a labelled value and a log field (`curl -d refresh_token=…`,
  `export access_token=…`, `--refresh_token=…`, `-accessToken=…`, `env:refresh_token=…`,
  `--env=access_token=…`, `body: client_secret=…`). A quoted value
  loses its quotes and is read as a literal; a bare one is read as code is, so a value with code
  punctuation (`(`, `)`, `,`, `;`, brackets, quotes) stays. They are not secret names anywhere
  else, so code that names one (`access_token = self._session.access_token_value`,
  `f(refresh_token=value)`, `f(a, refresh_token=value2)`, `const { accessToken } = …`) is left
  alone, and so is a reference or placeholder (`?access_token=$ACCESS_TOKEN`,
  `refresh_token=YOUR_REFRESH_TOKEN`, `access_token=<your token>`);
- since 2026-12-03 (OP-P0-03), the `secret` of an MSAL token cache entry (the Azure CLI's
  `msal_token_cache.json`) whose `credential_type` names a token (`AccessToken`, `RefreshToken`,
  `IdToken`), before or after it in one object, across the lines of the indented cache and in
  structured content. A `secret` field in any other object stays;
- signed JWTs (`eyJ….eyJ….…`) and an explicitly labelled XOAUTH2 initial response
  (`AUTHENTICATE XOAUTH2 …`);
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

### Which formats the redaction may learn

A format joins `guardrails/secret_output.rs` only when all of these hold:

- it is a distinctive prefix or shape that can hardly be anything else;
- its false positives on the fixture corpus (the ordinary text the redaction tests must return
  byte for byte) have been counted, and the count is recorded beside the detector's tests;
- it can only withhold: it adds a marker in place of a value and never lets through text that
  another detector withholds.

A detector names a format, never a catalog item, a connector or a service's product. A tool whose
tokens have no such format is covered by its store row and token command row (see "Declared
credential rows"), not by a new detector. A short prefix that ordinary text also contains follows
the model of the `sl.` guard (`is_mixed_token`): the text after the prefix must hold a digit, an
upper-case and a lower-case letter, so a long identifier after `sl.` stays.

### Where the redaction runs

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

## Known gaps

This is a safety net against mistakes and against a cooperative model being steered, not a
boundary against a determined adversary — the same ruling that governs
[privacy tiers](privacy-tiers.md).

- **An array assignment** (`A=(~/.aws/cred*)`, then `cat "$A"`) is not read as one. Its
  parentheses are read as a zsh glob qualifier and dropped, so the elements are never judged,
  though bash and zsh glob them and `$A` names the first. Found by reading on 2026-12-03, not yet
  fixed.
- **A path a program assembles while it runs** — `python -c` joining `".aws"` and
  `"credentials"`, base64, a script written a turn earlier — is invisible to a text scan. Only
  the output redaction stands behind it, and only for the formats above.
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
- **A file written by a here-document and run later** is beyond the check, as any script
  written earlier is. A data body is still held to the floor (above), but a path in it whose end
  only *could* name a secret, such as `cd "$(…)"` followed by `cat credentials`, is let through
  when the body only writes a file.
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
- **Account sign-ins the floor does not name** (OP-P0-03). A tool with no declared credential row
  is not protected beyond the floor, and a row a catalog item needs is added in the catalog, not
  in the guard's code. Five stores that may hold a password
  or token in plain text wait on an owner decision and are readable: rclone's `rclone.conf`
  (whose remotes may hold tokens and obscured passwords), `~/.msmtprc` and `~/.mbsyncrc` (a
  `password` line), aerc's `accounts.conf` (a password in a source URL) and the `mcp-remote`
  token cache, and any file a declared row leaves readable beside its stores. A store a tool was
  told to keep elsewhere (`CLOUDSDK_CONFIG`, a tool's own state folder setting, the AWS CLI's login
  cache directory setting) is protected only where its own file name matches a pattern, and a
  recursive reader above it is not refused. Other commands that print a credential are not refused. `aws sts get-session-token`
  and `assume-role` and `aws sso get-role-credentials` print JSON whose `SecretAccessKey` (or
  `secretAccessKey`) and `SessionToken` the output redaction withholds, by name. `gh auth
  git-credential get` prints the GitHub token, which the redaction withholds by its `gh…_`
  shape.
  Two print a secret the redaction does not recognise: `aws ecr get-login-password`, whose
  registry password is a long base64 string with no name (it is normally piped to
  `docker login --password-stdin`, where it never reaches the model), and `git credential fill`,
  whose `password=` line is withheld only when the password has a shape the redaction knows (a
  GitHub token). A token printer started from code as a list
  (`subprocess.run(["gh", "auth", "token"])`) is not refused, as with the other readers, and
  neither is one that reads its subcommand from somewhere the guard does not follow (a file
  passed to `xargs -a`, a `read` from standard input). Variables and the shell's word splitting
  are followed for the readers refused by what they run and for the paths every command reads,
  a glob character assigned inside quotes included where the variable is used without them
  (`A="$HOME/.aws/cred*"; cat $A`, refused since 2026-12-03; until then this line claimed the
  paths were followed while that spelling read as a literal name), but not yet for the options
  and operands of the recursive readers: an option held in a variable
  (`F=-r; cp $F ~/.azure /tmp/x`), or an option and a folder held together in one
  (`A="-r $HOME/.azure"; cp $A /tmp/x`), is not read as an option, and a variable that holds both
  the folder and the destination (`A="$HOME/.azure /tmp/x"; cp -r $A`) is taken whole as the
  destination, so the rule for a store's folder does not see the copy.
- **Declared rows reach a running process only by adding** (OP-P0-03). A row a later document
  drops keeps applying in the daemon until it restarts, and a built-in extension's subprocess
  holds only the rows it started with, so a row loaded after it started reaches its own checks at
  its next start; the daemon's dispatch scan sees every load. A row whose program the guard
  cannot read from the command (a program started from code, or named at run time) is not
  refused, as with the floor's readers. A row's flag is read without knowing which options take
  a value, so a word the guard cannot know refuses the command (`gh auth status --hostname
  "$HOST"`), and a single-dash group of letters holding the flag's one-letter name refuses it
  even where the tool reads that word as one long option.
- **Account secrets with no recognisable shape** pass the output redaction: an MSAL `secret`
  outside a cache entry that names its `credential_type`, an API key or bearer token whose service
  documents no shape for it, and an OAuth field written as
  a YAML or TOML key or an assignment with blanks around `=` (`access_token: …`,
  `refresh_token = "…"`), right after code punctuation (`f(refresh_token=…)`,
  `{refresh_token=…}`, an attribute's dot in `self.refresh_token=…`), or with a bare value that has no digit or has code punctuation in it,
  all of which are read as code. The floor and the declared credential rows name the files that
  hold them instead.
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
  `C:\Users\…\.aws\credentials` — bare, quoted, or after `cd` — is resolved and matched. What is
  *not* modelled is PowerShell's own `$env:` expansion and `Set-Location`, and a backslash path that
  appears only inside a non-shell **code literal** (`python -c "open('C:\\…')"`): the code-literal
  scanner keys on `/`, so a `\`-only path there is missed. The output redactor is the backstop for
  that residue — it withholds the credential bytes from the result whatever the path spelling.

## Tests

```bash
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- secret_guard h1_ bb_23_ extension
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --test developer_guard_execution
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- secret_output extension_manager guardrails::tool_output
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- op_p0_03_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib -- secret_guard::declared brief1_
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- marketplace_declarations
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --lib -- crew::local_files
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --lib -- routes::shell
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --lib issue522
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-mcp --test developer_guard_execution issue522
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --features local-dictation --lib issue522
```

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
each body where the guard does. The `issue522` tests hold the
templates open through both guard constructors, the resolver and the real Developer tools, keep
their symlinked, globbed and differently named neighbours refused, and, at the dispatch boundary,
admit the Todo and `execute_code` free text while every other field, lookalike client and
Compute's `code` stay refused. `bb_23_` runs the Chrome key helper's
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
`op_p0_03_account_tests` in `secret_guard.rs` and the `op_p0_03_` tests in `secret_output.rs`)
hold every account sign-in to the floor by name before it exists, as spelled and in lower and
upper case, below the project too, and keep its neighbours readable; run the recursive readers
above each store, the glob reads of a store's folder and the token printers through the dispatch
scan and the resolver alone, beside the ordinary commands near each, with the printers' words
written to be split by the shell (a variable or substitution without quotes, a brace expansion, a
separator set in `IFS`); refuse a recursive read of each store's top folder with that store alone
in HOME (`op_p0_03_each_account_store_alone_refuses_its_top_folder`, which also keeps the
neighbours' folders readable) and of the stores `XDG_CONFIG_HOME` and `APPDATA` put outside HOME;
check that a printer's refusal names the command and why; judge each field of a split word as a
path (`op_p0_03_split_words_are_judged_field_by_field` beside
`op_p0_03_split_word_ordinary_commands_are_not_refused`, and
`op_p0_03_a_split_word_refusal_names_the_field`); read a printer's subcommand only where the tool
reads it (the `gh search` and `aws s3 cp` rows of the ordinary table); and hold the account token
shapes, the OAuth fields (in records, URLs, and parameters after a blank, a NUL, an option's dash,
a colon, a slash or an outer pair's `=`), the MSAL cache and whole
account store files to the redaction, each beside the ordinary text that must come back byte for
byte (base64 data, code that names an OAuth field, keyword arguments, a short or path-like
`token`, prose) and a second pass that finds nothing more.
`a_substitution_knows_whether_it_is_quoted` in `lex.rs` holds the lexer to marking a substitution
in double quotes, and `an_unset_ifs_reads_as_empty_and_as_the_default` in `expand.rs` holds an
`IFS` nothing sets to the two values a shell may start with. The shared H1 tables gain a direct read of each store and its neighbours, so
`developer__shell`'s check runs them too. A fake `proc` folder under the fake HOME stands
in for Linux's, so a glob over it is tested on every host. The fake key material is
assembled at run time so no key-shaped literal sits in the source. None of the tests reads the
real `~/.aws`, `~/.ssh` or `~/.config/biorouter`.

The declared credential rows are tested with invented ids only. The account tables run against
invented rows the fixtures declare with `declare_credentials`, as the daemon declares a live load.
`brief1_declared_credentials_tests` in `secret_guard.rs` holds a declared store refused in every
spelling, a declared token command refused (and allowed with `--help`), a program path glob
matched only below its folder with Go's boolean values, the floor holding with no declarations,
every store and token command of the embedded copy refused in a process that declared nothing
(the test reads the rows and names none), a live row reaching a guard already cached for a
folder, a row below the declarations floor never declared, and none of the names the declared
rows moved out of the guard appearing in its source. `secret_guard/declared/tests.rs` holds the
floor's rows, the program glob, the example path and command a test derives from a row, and a
row's round trip through its document form; the `marketplace_declarations` tests in
`crates/biorouter` hold a row absent from the embedded copy arriving from the live document and
every embedded store refused after a load. Both embedded-rows tests run each token command under
every program it lists (`declared::example_commands`, which writes a program glob whose folders
hold blanks as one shell word), and the invented rows include such a glob and one with a wildcard
folder. `a_value_copied_from_a_for_variable_keeps_its_glob` holds a `for` variable's pattern live
through a copy, beside the ordinary H1 row `F=cred*; cd ~/.aws; cat "$F"`.

## Related documentation

- [Privacy tiers](privacy-tiers.md) — the tier barrier this floor sits beside, and the
  safety-not-security ruling both follow
- [Secret storage](secret-storage.md) — where the provider keys the redaction recognises are kept
- [Permission modes](permission-modes.md) — why no mode, Autonomous included, opens this floor
