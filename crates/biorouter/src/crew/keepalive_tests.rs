//! D-KEEPALIVE (Q2-01): an idle connection's bridge is kept alive by a verified heartbeat, and a
//! bridge found gone is dialled again the way Connect does it, with no prompt, never after a
//! Disconnect, and never in a tight loop. Each test drives a real `connect` against a scripted
//! `ssh` whose every bridge (one per spawn) follows a line of `plan`.
#![cfg(unix)]

use super::keepalive::KeepaliveTiming;
use super::link_state::LinkState;
use super::stay_connected::{Change, Ended, Saved};
use super::*;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const WORKSPACE_ID: &str = "4b4b4b4b-4b4b-44b4-84b4-4b4b4b4b4b4b";
const CONNECTION_ID: &str = "keepalive-connection";
const NONCE: &str = "keepalive-nonce";
const NODE: &str = "7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e7e";

fn workspace_key() -> SigningKey {
    SigningKey::from_bytes(&[23; 32])
}

fn device_key() -> SigningKey {
    SigningKey::from_bytes(&[24; 32])
}

fn connection() -> Connection {
    let device = device_key().verifying_key().to_bytes();
    Connection {
        id: CONNECTION_ID.into(),
        node_id: None,
        name: "keepalive fixture".into(),
        ssh_target: "crew@example.test".into(),
        port: None,
        identity_file: None,
        proxy_jump: None,
        socket_path: "/run/crew.sock".into(),
        owner_uid: 10001,
        workspace_id: WORKSPACE_ID.into(),
        workspace_public_key: hex(&workspace_key().verifying_key().to_bytes()),
        remote_root: None,
        remote_execution: false,
        remote_access: Default::default(),
        cluster_connection_id: "keepalive-cluster".into(),
        mode: ClusterMode::Public,
        institution_id: None,
        policy_epoch: 1,
        status: "disconnected".into(),
        last_error: None,
        device_id: hex(&Sha256::digest(device)),
        public_key: hex(&device),
    }
}

/// The broker's `hello` over [`NONCE`], signed (v1) by the pinned workspace key.
fn hello() -> Value {
    signed_hello(NODE, false, &["human_chat"])
}

/// A `hello` from `node` over [`NONCE`], v1-signed by the pinned workspace key and, with `v2`,
/// also v2-signed over the workspace's name, mode, institution, epoch and `capabilities`.
fn signed_hello(node: &str, v2: bool, capabilities: &[&str]) -> Value {
    let c = connection();
    let key = workspace_key();
    let signature = hex(&key
        .sign(&biorouter_crew::hello_v1_payload(
            &c.workspace_id,
            c.owner_uid,
            NONCE,
            &c.workspace_public_key,
            node,
        ))
        .to_bytes());
    let mut hello = json!({
        "protocol": 1,
        "workspace_id": c.workspace_id,
        "host_uid": c.owner_uid,
        "workspace_public_key": c.workspace_public_key,
        "challenge_nonce": NONCE,
        "node_id": node,
        "capabilities": capabilities,
        "signature": signature,
    });
    if v2 {
        let signature_v2 = hex(&key
            .sign(
                &biorouter_crew::HelloV2 {
                    workspace_id: &c.workspace_id,
                    host_uid: c.owner_uid,
                    challenge_nonce: NONCE,
                    workspace_public_key: &c.workspace_public_key,
                    node_id: node,
                    mode: &biorouter_crew::Mode::Public,
                    institution_id: None,
                    policy_epoch: 1,
                    name: Some("lab"),
                    capabilities,
                }
                .signing_payload(),
            )
            .to_bytes());
        hello["mode"] = json!("public");
        hello["institution_id"] = Value::Null;
        hello["policy_epoch"] = json!(1);
        hello["name"] = json!("lab");
        hello["signature_v2"] = json!(signature_v2);
    }
    hello
}

/// A scripted `ssh`. `-G` answers settings the preflight accepts. Each bridge spawn takes the
/// next line of `plan`: `serve` answers everything; `end-after-N` answers N requests and then
/// exits at once, before anyone writes another, as a bridge whose `ssh` was killed does;
/// `drop-after-N` answers N requests and
/// then ends on the next without answering, as a bridge the broker dropped does
/// (`join-drop-after-N` too, announcing `join_by_name_v1` first); `v2-then-v1` answers its
/// first `hello` v2-signed and every later one v1 only, as a relay stripping the signature
/// would; `other-node-after-1` answers later `hello`s from a different node; `revoked`
/// answers `hello` and `auth.challenge` but refuses every other request as a device the
/// workspace does not know (`unauthorized: unknown device`), and `member-then-revoked` does
/// so after answering the first; `grant-expired` refuses every worker request (one carrying a
/// run credential) as a run the workspace no longer honors (`grant_expired`), and
/// `channel-gone` as a channel the person is no longer in (`forbidden: channel unavailable`);
/// `refuse-revoke` refuses `run.revoke` as a run the workspace does not know; `auth` and
/// `unreachable` fail before any request, as OpenSSH does; `broker-stopped` fails before any
/// request as the bridge does when its workspace server is not running (`Error: No such file
/// or directory (os error 2)`, exit 1: SSH worked); `broker-lost-after-N` answers N requests and
/// then, at the next, exits as the bridge does when its server went away under it (`Error:
/// broker_unavailable: …`, exit 1); `workspace-deleted` fails before any request as the bridge
/// does when it finds only the tombstone a deleted workspace's server left (`Error:
/// workspace_deleted: …`, exit 1, L7). Once a test has created `hello-deleted` under the root,
/// every `hello` says `"state": "deleted"`, as a server counting down to its erase answers
/// ([`deleted_hello`]). `run.create` answers
/// [`REGRANTED_RUN`], and `workspace.snapshot` answers [`grant_snapshot`] once a test has created
/// `grant-snapshot` under the root ([`allow_grants`]), or the account's devices once a test has
/// written `devices-snapshot` there ([`list_devices`]); every other test's probes get the
/// generic answer they always did. `context.manifest` answers [`manifest`]; `blob.read` and `blob.status` answer for
/// `blob-new` and `blob-old` ([`blob_read`], [`blob_status`]), `blob.read` answers for any
/// `blob-bulk-N` as a file named `blob-bulk-N.csv` ([`bulk_read`]), and every other blob is
/// refused, as the broker refuses one outside the run. `remote.read` answers [`remote_file`] and
/// `blob.begin` [`BEGUN_BLOB`], for `remote.attach`; `drop-at-post` exits at the first
/// `run.project`, once it is written. `storage-stops` refuses `message.post` as a server that
/// has stopped saving (`storage_full`), after which every `hello` says so
/// ([`storage_stopped_hello`]) until a test removes `storage-stopped` under the root; it refuses
/// `blob.chunk` as one attachment that could not be written, which stops nothing. Every request line is logged as `<spawn> <line>` to
/// `requests.log`.
///
/// `hang-before-auth` never says a word, and `hang-after-auth` only that the sign-in was taken;
/// both leave their pid in `hung-<spawn>` ([`hung`]). `closed-early` ends as a server that closes
/// the connection before the sign-in does, and `quota` as a bridge the workspace has no place left
/// for. `freeze-after-N` answers N requests and then none, though it still runs, and
/// `wait-after-N` answers N and the next ones only once a test has put `go-on` under the root.
/// Every bridge leaves its pid in `pid-<spawn>` ([`pid_of`]). `account-<role>` knows which account
/// asks: it offers `account_identity_v1` and answers `account.status` with that role.
///
/// With `-M` the script is a sign-in's master, known by the name of its control socket, which
/// `-O check` finds and `-O exit` ends; masters are not counted as spawns. With
/// `ends-when-asked` under the root, one ends right after it answered a check, and with
/// `silent-once` the next check gets no answer, or with `slow-check` one after a second. While
/// `no-room` is there, a master answers and takes no bridge. While
/// `needs-sign-in` is there, a bridge that goes over no master is refused. Every bridge leaves
/// its arguments in `args-<spawn>`, and the name of the socket it went over in `over-<spawn>`.
fn write_fake_ssh(root: &Path, plan: &[&str]) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join("plan"), format!("{}\n", plan.join("\n"))).unwrap();
    let hello = hello().to_string();
    let hello_v2 = signed_hello(NODE, true, &["human_chat"]).to_string();
    let hello_other = signed_hello(&"5d".repeat(32), false, &["human_chat"]).to_string();
    let hello_join = signed_hello(NODE, false, &["human_chat", "join_by_name_v1"]).to_string();
    let hello_account =
        signed_hello(NODE, true, &["human_chat", "account_identity_v1"]).to_string();
    let hello_storage = storage_stopped_hello().to_string();
    let hello_deleted = deleted_hello().to_string();
    let manifest = manifest().to_string();
    let read_new = blob_read("blob-new", NEW_CSV).to_string();
    let read_old = blob_read("blob-old", OLD_CSV).to_string();
    let status_new = blob_status("blob-new", NEW_CSV).to_string();
    let status_old = blob_status("blob-old", OLD_CSV).to_string();
    let read_bulk = bulk_read().to_string();
    let read_remote = remote_file().to_string();
    let begun = json!({"id": BEGUN_BLOB}).to_string();
    let snapshot = grant_snapshot().to_string();
    let run_create = json!({"run": {"id": REGRANTED_RUN, "protected_context": false,
        "expires_at": 4_102_444_800u64}, "credential": "regranted-credential"})
    .to_string();
    for text in [
        &snapshot,
        &run_create,
        &hello,
        &hello_v2,
        &hello_other,
        &hello_join,
        &hello_account,
        &hello_storage,
        &hello_deleted,
        &manifest,
        &read_new,
        &read_old,
        &status_new,
        &status_old,
        &read_bulk,
        &read_remote,
        &begun,
    ] {
        assert!(!text.contains('\'') && !text.contains('%'));
    }
    let challenge = json!({"workspace_id": WORKSPACE_ID, "nonce": "nonce", "uid": 10001});
    let script = format!(
        r#"#!/bin/sh
root='{root}'
if [ "$1" = "-G" ]; then
  user=crew
  case "$*" in *other-login@*) user=other-login ;; esac
  printf '%s\n' 'hostname 127.0.0.1' 'port 22' 'stricthostkeychecking yes' \
    'forwardagent no' 'forwardx11 no' 'permitlocalcommand no' \
    'clearallforwardings yes' 'nohostauthenticationforlocalhost no' \
    'tunnel no' 'forkafterauthentication no' \
    'gssapidelegatecredentials no' 'proxycommand none' \
    'controlmaster no' 'controlpersist no' 'controlpath none' \
    "user $user" 'batchmode yes'
  exit 0
fi
before='' socket='' master='' asked='' over_only=''
for arg; do
  case "$before" in
    -S) socket=$arg ;;
    -O) asked=$arg ;;
  esac
  case "$arg" in
    -M) master=yes ;;
    ProxyCommand=false) over_only=yes ;;
  esac
  before=$arg
done
signed_in="$root/master-${{socket##*/}}"
if [ -n "$master" ]; then
  printf '%s\n' "$$" > "$signed_in"
  exec sleep 600
fi
over=$(cat "$signed_in" 2>/dev/null) && kill -0 "$over" 2>/dev/null || over=''
case "$asked" in
  check)
    [ -n "$over" ] || exit 255
    [ -e "$root/silent-once" ] && rm -f "$root/silent-once" && exec sleep 600
    [ -e "$root/slow-check" ] && rm -f "$root/slow-check" && sleep 1
    printf 'Master running (pid=%s)\r\n' "$over" >&2
    [ -e "$root/ends-when-asked" ] && rm -f "$signed_in" && kill "$over"
    exit 0 ;;
  ?*)
    [ -n "$over" ] && rm -f "$signed_in" "$socket" && kill "$over"
    exit 0 ;;
esac
[ -e "$root/no-room" ] && over=''
n=$(cat "$root/spawns" 2>/dev/null || echo 0)
n=$((n+1))
printf '%s\n' "$n" > "$root/spawns"
printf '%s\n' "$$" > "$root/pid-$n"
printf '%s\n' "$@" > "$root/args-$n"
if [ -n "$over" ]; then
  printf '%s\n' "${{socket##*/}}" > "$root/over-$n"
elif [ -n "$over_only" ]; then
  printf '%s\n' 'Connection closed by UNKNOWN port 65535' >&2
  exit 255
elif [ -e "$root/needs-sign-in" ]; then
  printf '%s\n' 'crew@example.test: Permission denied (publickey,keyboard-interactive).' >&2
  exit 255
fi
plan=$(sed -n "${{n}}p" "$root/plan")
[ -z "$plan" ] && plan=serve
case "$plan" in
  auth)
    printf '%s\n' 'crew@example.test: Permission denied (publickey,keyboard-interactive).' >&2
    exit 255 ;;
  unreachable)
    printf '%s\n' 'ssh: connect to host example.test port 22: Connection refused' >&2
    exit 255 ;;
  broker-stopped)
    printf '%s\n' 'Error: No such file or directory (os error 2)' >&2
    exit 1 ;;
  workspace-deleted)
    printf '%s\n' 'Error: workspace_deleted: The host deleted this workspace. Remove it from this computer.' >&2
    exit 1 ;;
  closed-early)
    printf '%s\n' 'Connection closed by 127.0.0.1 port 22' >&2
    exit 255 ;;
  quota)
    printf '%s\n' 'Error: quota_exceeded: too many connections for this account' >&2
    exit 1 ;;
  hang-*-auth)
    [ "$plan" = hang-after-auth ] &&
      printf '%s\n' 'Authenticated to 127.0.0.1 ([127.0.0.1]:22) using "publickey".' >&2
    printf '%s\n' "$$" > "$root/hung-$n"
    exec sleep 600 ;;
esac
answered=0
signed=0
while IFS= read -r line; do
  # The bridge.hello every verified connect asks: answered as an older bridge's broker does,
  # and kept out of the log and the counts the plans read, so each plan means what it did.
  case "$line" in
    *'"method":"bridge.hello"'*)
      # Parameter expansion, not a `sed` child: a fork per connect slowed every timed plan.
      id=${{line#*'"id":"'}}
      id=${{id%%'"'*}}
      printf '{{"id":"%s","error":{{"code":"unsupported","message":"unsupported: method unavailable"}}}}\n' "$id"
      continue ;;
  esac
  printf '%s %s\n' "$n" "$line" >> "$root/requests.log"
  case "$plan" in
    drop-at-post) case "$line" in *'"method":"run.project"'*) exit 0 ;; esac ;;
    *drop-after-*) [ "$answered" -ge "${{plan##*drop-after-}}" ] && exit 0 ;;
    freeze-after-*) [ "$answered" -ge "${{plan##*freeze-after-}}" ] && exec sleep 600 ;;
    wait-after-*)
      while [ "$answered" -ge "${{plan##*wait-after-}}" ] && [ -d "$root" ] && [ ! -e "$root/go-on" ]
      do sleep 0.1; done ;;
    broker-lost-after-*)
      if [ "$answered" -ge "${{plan##*broker-lost-after-}}" ]; then
        printf '%s\n' 'Error: broker_unavailable: the workspace server closed the connection; reconnect to continue' >&2
        exit 1
      fi ;;
  esac
  answered=$((answered+1))
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  if printf '%s\n' "$line" | grep -q '"method":"hello"'; then
    body='{hello}'
    case "$plan" in
      v2-then-v1) [ "$answered" -eq 1 ] && body='{hello_v2}' ;;
      other-node-after-1) [ "$answered" -gt 1 ] && body='{hello_other}' ;;
      join-drop-after-*) body='{hello_join}' ;;
      account-*) body='{hello_account}' ;;
    esac
    [ -e "$root/storage-stopped" ] && body='{hello_storage}'
    [ -e "$root/hello-deleted" ] && body='{hello_deleted}'
    printf '{{"id":"%s","result":%s}}\n' "$id" "$body"
  elif [ "$plan" = grant-expired ] && printf '%s\n' "$line" | grep -q '"credential":'; then
    printf '{{"id":"%s","error":{{"code":"grant_expired","message":"grant_expired: run revoked, expired or policy changed"}}}}\n' "$id"
  elif [ "$plan" = channel-gone ] && printf '%s\n' "$line" | grep -q '"credential":'; then
    printf '{{"id":"%s","error":{{"code":"forbidden","message":"forbidden: channel unavailable"}}}}\n' "$id"
  elif [ "$plan" = refuse-revoke ] && printf '%s\n' "$line" | grep -q '"method":"run.revoke"'; then
    printf '{{"id":"%s","error":{{"code":"forbidden","message":"forbidden: owned run unavailable"}}}}\n' "$id"
  elif printf '%s\n' "$line" | grep -q '"method":"account.status"'; then
    printf '{{"id":"%s","result":{{"role":"%s"}}}}\n' "$id" "${{plan#account-}}"
  elif printf '%s\n' "$line" | grep -q '"method":"enrollment.pending"'; then
    printf '{{"id":"%s","result":{{"invited":false}}}}\n' "$id"
  elif printf '%s\n' "$line" | grep -q '"method":"auth.challenge"'; then
    printf '{{"id":"%s","result":%s}}\n' "$id" '{challenge}'
  elif printf '%s\n' "$line" | grep -q '"method":"context.manifest"'; then
    printf '{{"id":"%s","result":%s}}\n' "$id" '{manifest}'
  elif printf '%s\n' "$line" | grep -qE '"method":"blob[.](read|status)"'; then
    body=''
    case "$line" in
      *'"method":"blob.read"'*'"blob_id":"blob-new"'*|*'"blob_id":"blob-new"'*'"method":"blob.read"'*) body='{read_new}' ;;
      *'"method":"blob.read"'*'"blob_id":"blob-old"'*|*'"blob_id":"blob-old"'*'"method":"blob.read"'*) body='{read_old}' ;;
      *'"method":"blob.status"'*'"blob_id":"blob-new"'*|*'"blob_id":"blob-new"'*'"method":"blob.status"'*) body='{status_new}' ;;
      *'"method":"blob.status"'*'"blob_id":"blob-old"'*|*'"blob_id":"blob-old"'*'"method":"blob.status"'*) body='{status_old}' ;;
      *'"method":"blob.read"'*'"blob_id":"blob-bulk-'*|*'"blob_id":"blob-bulk-'*'"method":"blob.read"'*)
        bulk=$(printf '%s\n' "$line" | sed -n 's/.*"blob_id":"\(blob-bulk-[0-9]*\)".*/\1/p')
        [ -n "$bulk" ] && body=$(printf '%s\n' '{read_bulk}' | sed "s/BULK-ID/$bulk/g") ;;
    esac
    if [ -n "$body" ]; then
      printf '{{"id":"%s","result":%s}}\n' "$id" "$body"
    else
      printf '{{"id":"%s","error":{{"code":"forbidden","message":"forbidden: attachment unavailable"}}}}\n' "$id"
    fi
  else
    signed=$((signed+1))
    refuse=0
    case "$plan" in
      revoked) refuse=1 ;;
      member-then-revoked) [ "$signed" -gt 1 ] && refuse=1 ;;
    esac
    if [ "$refuse" = 1 ]; then
      printf '{{"id":"%s","error":{{"code":"unauthorized","message":"unauthorized: unknown device"}}}}\n' "$id"
    elif [ "$plan" = storage-stops ] && printf '%s\n' "$line" | grep -q '"method":"message.post"'; then
      : > "$root/storage-stopped"
      printf '{{"id":"%s","error":{{"code":"storage_full","message":"storage_full: The workspace server ran out of disk space and has stopped saving changes."}}}}\n' "$id"
    elif [ "$plan" = storage-stops ] && printf '%s\n' "$line" | grep -q '"method":"blob.chunk"'; then
      printf '{{"id":"%s","error":{{"code":"storage_full","message":"storage_full: The workspace server is out of disk space, so this could not be saved. Ask the host to free space on the server, then try again."}}}}\n' "$id"
    elif printf '%s\n' "$line" | grep -q '"method":"run.create"'; then
      printf '{{"id":"%s","result":%s}}\n' "$id" '{run_create}'
    elif printf '%s\n' "$line" | grep -q '"method":"remote.read"'; then
      printf '{{"id":"%s","result":%s}}\n' "$id" '{read_remote}'
    elif printf '%s\n' "$line" | grep -q '"method":"blob.begin"'; then
      printf '{{"id":"%s","result":%s}}\n' "$id" '{begun}'
    elif [ -e "$root/grant-snapshot" ] && printf '%s\n' "$line" | grep -q '"method":"workspace.snapshot"'; then
      printf '{{"id":"%s","result":%s}}\n' "$id" '{snapshot}'
    elif [ -e "$root/devices-snapshot" ] && printf '%s\n' "$line" | grep -q '"method":"workspace.snapshot"'; then
      printf '{{"id":"%s","result":%s}}\n' "$id" "$(cat "$root/devices-snapshot")"
    else
      printf '{{"id":"%s","result":{{"accepted_method":"fixture"}}}}\n' "$id"
    fi
  fi
  case "$plan" in
    end-after-*) [ "$answered" -ge "${{plan##*end-after-}}" ] && exit 0 ;;
  esac
done
"#,
        root = root.display(),
    );
    crate::test_sandbox::write_executable(bin.join("ssh"), script, 0o700);
}

/// A `hello` from a server that has stopped saving changes (W2-BRK-3): the fixture's own, with
/// the unsigned `state` and `storage` the broker adds.
fn storage_stopped_hello() -> Value {
    let mut hello = hello();
    hello["state"] = json!("storage_failed");
    hello["storage"] = json!({"code": "storage_full",
        "message": "The workspace server ran out of disk space and has stopped saving changes.",
        "since": 1_790_000_000u64});
    hello
}

/// A `hello` from a server whose host deleted the workspace, counting down to its erase (OW-5):
/// the fixture's own, with the unsigned `state` the broker adds.
fn deleted_hello() -> Value {
    let mut hello = hello();
    hello["state"] = json!("deleted");
    hello
}

/// The run a grant made against the scripted broker gets.
const REGRANTED_RUN: &str = "regranted-run";

/// Let a grant be made against the scripted broker: `workspace.snapshot` answers
/// [`grant_snapshot`] from now on.
fn allow_grants(root: &Path) {
    fs::write(root.join("grant-snapshot"), "").unwrap();
}

/// `workspace.snapshot` of the fixture's public workspace, holding the grant's channel.
fn grant_snapshot() -> Value {
    json!({
        "workspace": {"id": WORKSPACE_ID, "host_uid": 10001, "mode": "public",
            "institution_id": null, "policy_epoch": 1, "name": "lab"},
        "principals": [],
        "teams": [],
        "channels": [{"id": "keepalive-channel", "name": "data"}],
        "protected_channel_ids": []
    })
}

/// The CSV the fixture's newest `gina-assay.csv` holds.
const NEW_CSV: &str = "sample,signal\nS1,12.7\nS2,7.8\n";
/// The CSV its earlier `gina-assay.csv` holds.
const OLD_CSV: &str = "sample,signal\nS1,99.9\nS2,7.8\n";

/// `context.manifest`: two messages in `#data`, each sharing a `gina-assay.csv`, with the
/// broker's `people` map naming their author.
fn manifest() -> Value {
    let message = |id: &str, created_at: u64, blob: &str, run: Value| {
        json!({"id": id, "sequence": id, "channel_id": "keepalive-channel",
            "actor_id": "principal-gina", "run_id": run, "body": "Shared a file",
            "created_at": created_at, "restricted": false, "source_channels": [],
            "attachments": [blob], "references": [], "status": null})
    };
    // The newer post is Gina's agent's (a run's), the older her own.
    json!({
        "run_id": "keepalive-run", "policy_epoch": 1, "source_channels": ["keepalive-channel"],
        "messages": [
            message("message-new", 1_790_214_527, "blob-new", json!("gina-agent-run")),
            message("message-old", 1_790_214_441, "blob-old", Value::Null),
        ],
        "restricted": false,
        "people": {"principal-gina": {"username": "crew_gina", "display_name": "Gina Rossi", "active": true}},
        "channel_names": {"keepalive-channel": "data"},
    })
}

/// `blob.status` of one of the fixture's two `gina-assay.csv` uploads: the broker's blob.
fn blob_status(id: &str, csv: &str) -> Value {
    let size = csv.len();
    json!({"run_id": null, "id": id, "owner_id": "principal-gina",
        "channel_id": "keepalive-channel", "name": "gina-assay.csv",
        "media_type": "application/octet-stream", "size": size, "sha256": "00",
        "offset": size, "complete": true, "restricted": false,
        "source_channels": ["keepalive-channel"]})
}

/// `blob.read` of one of them, as the broker answers it: the chunk hex-encoded.
fn blob_read(id: &str, csv: &str) -> Value {
    let size = csv.len();
    json!({
        "blob": blob_status(id, csv),
        "offset": 0,
        "data_hex": hex(csv.as_bytes()),
        "next_offset": size,
        "complete": true,
    })
}

/// `blob.read` of a `blob-bulk-N` file, with `BULK-ID` where the fixture writes the blob's ID:
/// one of as many distinct files as a test reads, each named after its ID.
fn bulk_read() -> Value {
    let mut read = blob_read("BULK-ID", NEW_CSV);
    read["blob"]["name"] = json!("BULK-ID.csv");
    read
}

/// `remote.read` of the file `remote.attach` attaches: two bytes, hex-encoded.
fn remote_file() -> Value {
    json!({"size": 2, "sha256": hex(&Sha256::digest(b"hi")), "data_hex": hex(b"hi")})
}

/// The upload `blob.begin` starts for `remote.attach`.
const BEGUN_BLOB: &str = "blob-attached";

fn spawns(root: &Path) -> usize {
    fs::read_to_string(root.join("spawns"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// Every request frame any bridge received, in order.
fn frames(root: &Path) -> Vec<Value> {
    fs::read_to_string(root.join("requests.log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line.split_once(' ')?.1).ok())
        .collect()
}

/// `(spawn, method)` for every request any bridge received, in order.
fn requests(root: &Path) -> Vec<(usize, String)> {
    fs::read_to_string(root.join("requests.log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (spawn, frame) = line.split_once(' ')?;
            let frame: Value = serde_json::from_str(frame).ok()?;
            Some((spawn.parse().ok()?, frame["method"].as_str()?.to_owned()))
        })
        .collect()
}

fn fast(retry: Duration) -> KeepaliveTiming {
    KeepaliveTiming {
        tick: Duration::from_millis(40),
        idle: Duration::from_millis(80),
        probe_before_use: Duration::from_secs(600),
        request_wait: Duration::from_secs(4),
        retry_delays: [retry; 3],
        late_retry_every: retry,
        broker_down_every: retry,
        ended_check: Duration::from_millis(40),
        revocation_retry_first: Duration::from_millis(40),
        revocation_retry_max: Duration::from_millis(160),
        look_for: Duration::from_secs(2),
    }
}

/// `timing` with later network retries every `every` (Q3-11).
fn with_late_retries(timing: KeepaliveTiming, every: Duration) -> KeepaliveTiming {
    KeepaliveTiming {
        late_retry_every: every,
        ..timing
    }
}

/// `timing` for a request that is to be carried by the next bridge: under load, one dial of the
/// fixture takes longer than a person would wait.
fn patient(timing: KeepaliveTiming) -> KeepaliveTiming {
    KeepaliveTiming {
        request_wait: Duration::from_secs(60),
        ..timing
    }
}

struct Fixture {
    root: PathBuf,
    manager: Arc<CrewManager>,
    _env: env_lock::EnvGuard<'static>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

async fn fixture(label: &str, plan: &[&str], timing: KeepaliveTiming) -> Fixture {
    fixture_with(label, plan, timing, |root| {
        CrewManager::shared(root.join("manager")).unwrap()
    })
    .await
}

/// [`fixture`] on this process's own manager, the one a sign-in window uses.
async fn sign_in_fixture(label: &str, plan: &[&str], timing: KeepaliveTiming) -> Fixture {
    fixture_with(label, plan, timing, |_| manager().unwrap()).await
}

async fn fixture_with(
    label: &str,
    plan: &[&str],
    timing: KeepaliveTiming,
    manager: impl FnOnce(&Path) -> Arc<CrewManager>,
) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "biorouter-crew-keepalive-{label}-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    write_fake_ssh(&root, plan);
    let profile = root.join("profile");
    // The home folder too: a sign-in's terminal starts there.
    fs::create_dir_all(profile.join("home")).unwrap();
    let original_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{original_path}", root.join("bin").display());
    let profile = profile.to_string_lossy().into_owned();
    let env = crate::test_sandbox::relocate_path_root_and(
        profile.as_str(),
        [
            ("BIOROUTER_DEV_PROFILE_ROOT", Some(profile.as_str())),
            ("BIOROUTER_DISABLE_KEYRING", Some("true")),
            ("PATH", Some(path.as_str())),
        ],
    );
    *super::TEST_HELLO_NONCE.lock().unwrap() = Some(NONCE.into());
    let manager = manager(&root);
    manager.set_keepalive_timing(timing);
    manager.registry.lock().await.connections.push(connection());
    manager
        .write_credential(
            &format!("device:{CONNECTION_ID}"),
            &hex(&device_key().to_bytes()),
        )
        .unwrap();
    Fixture {
        root,
        manager,
        _env: env,
    }
}

async fn status(manager: &CrewManager) -> (String, Option<String>) {
    let c = manager.connection(CONNECTION_ID).await.unwrap();
    (c.status, c.last_error)
}

/// Whether the daemon is dialling the fixture's connection by itself, or will.
fn owed(manager: &CrewManager) -> bool {
    manager.keeper.get().is_some_and(|keeper| {
        matches!(
            keeper.view(CONNECTION_ID).state,
            LinkState::Reconnecting | LinkState::Retrying
        )
    })
}

/// How long until that dial, while nothing is being dialled.
fn next_try_in(manager: &CrewManager) -> Option<Duration> {
    manager.comes_back(CONNECTION_ID).flatten()
}

/// Wait up to ten seconds for `condition`.
#[track_caller]
fn until(mut condition: impl AsyncFnMut() -> bool) -> impl std::future::Future<Output = ()> {
    let asked_at = std::panic::Location::caller();
    async move {
        for _ in 0..500 {
            if condition().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the condition of {asked_at} never held");
    }
}

#[tokio::test]
async fn an_idle_bridge_gets_verified_heartbeats_and_stays_the_same_bridge() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("heartbeat", &["serve"], fast(Duration::from_secs(60))).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || {
        requests(&root)
            .iter()
            .filter(|(_, method)| method == "hello")
            .count()
            >= 3
    })
    .await;
    assert_eq!(spawns(&f.root), 1, "the same bridge, never a new one");
    assert!(
        requests(&f.root)
            .iter()
            .all(|(_, method)| method == "hello"),
        "a heartbeat is only ever a hello: {:?}",
        requests(&f.root)
    );
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

#[tokio::test]
async fn a_bridge_dropped_while_idle_is_dialled_again_without_a_prompt() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "redial",
        &["drop-after-1", "serve"],
        fast(Duration::from_secs(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    // The re-dialled bridge verified the same pinned node, and is kept alive in turn.
    let c = f.manager.connection(CONNECTION_ID).await.unwrap();
    assert_eq!(c.node_id.as_deref(), Some(NODE));
    until(async || {
        requests(&root)
            .iter()
            .filter(|(spawn, method)| *spawn == 2 && method == "hello")
            .count()
            >= 2
    })
    .await;
    assert_eq!(spawns(&f.root), 2);
}

#[tokio::test]
async fn a_redial_that_needs_sign_in_stops_at_once_and_says_why() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "redial-auth",
        &["drop-after-1", "auth", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || {
        let (state, error) = status(&manager).await;
        state == "disconnected" && error.is_some_and(|error| error.contains("sign in"))
    })
    .await;
    // Several retry gaps later: no retry, because only a person can sign in.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 2);
    let (state, error) = status(&f.manager).await;
    assert_eq!(state, "disconnected");
    let error = error.expect("the real reason is shown");
    assert!(
        error.starts_with("Couldn't sign in to example.test as crew"),
        "{error}"
    );
    assert!(f.manager.transport(CONNECTION_ID).await.is_err());
}

#[tokio::test]
async fn a_network_failure_is_retried_a_few_times_with_gaps_then_less_often() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "redial-network",
        &[
            "drop-after-1",
            "unreachable",
            "unreachable",
            "unreachable",
            "unreachable",
            "serve",
        ],
        with_late_retries(fast(Duration::from_millis(60)), Duration::from_secs(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || spawns(&root) == 5).await;
    // The first re-dial and three quick retries, then the long gap: never a tight loop.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(spawns(&f.root), 5);
    let (state, error) = status(&f.manager).await;
    assert_eq!(state, "disconnected");
    assert!(error.is_some(), "the failure stays visible");
    assert!(owed(&f.manager), "and it is tried again, less often");

    // A person's Connect still works at once, with no keepalive debt left over.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
    assert!(!owed(&f.manager));
}

#[tokio::test]
async fn a_network_failure_that_clears_reconnects_on_a_retry() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "redial-network-clears",
        &["drop-after-1", "unreachable", "serve"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 3 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
}

#[tokio::test]
async fn a_disconnect_is_never_undone_by_the_keepalive() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // Idle and connected, then the person disconnects: nothing dials again.
    let f = fixture("disconnect", &["serve"], fast(Duration::from_millis(30))).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1);
    assert_eq!(status(&f.manager).await.0, "disconnected");
    // The fixture holds the environment lock; let it go before the next one takes it.
    drop(f);

    // A re-dial waiting out its gap after a network failure: the person disconnects in the
    // gap, and the retry never happens.
    let f = fixture(
        "disconnect-during-retry",
        &["drop-after-1", "unreachable", "serve"],
        fast(Duration::from_millis(400)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || spawns(&root) == 2).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(spawns(&f.root), 2, "no retry after a Disconnect");
    assert_eq!(status(&f.manager).await.0, "disconnected");
}

/// A command that only has to ask the workspace something connects it for a look. That says
/// nothing about what the person wants, so the bridge ends by itself, also when the command was
/// stopped before it could end it, and an end of the membership stays.
#[tokio::test]
async fn a_look_saves_nothing_and_ends_by_itself() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("look", &[], fast(Duration::from_secs(2))).await;
    let manager = &f.manager;
    let chosen = || {
        let choice = manager
            .choices
            .read()
            .connections
            .get(CONNECTION_ID)
            .cloned();
        choice.map(|choice| (choice.wanted, choice.ended))
    };
    let state = || manager.keeper().unwrap().view(CONNECTION_ID).state;
    manager.connect(CONNECTION_ID).await.unwrap();
    manager.disconnect(CONNECTION_ID).await.unwrap();
    for (ended, reads_as) in [
        (None, LinkState::Off),
        (Some(Ended::Membership), LinkState::Ended),
    ] {
        if let Some(why) = ended {
            let edit = &mut |saved: &mut Saved| {
                let choice = saved.connections.get_mut(CONNECTION_ID).unwrap();
                choice.end(why);
            };
            manager.choices.change(edit).unwrap();
        }
        let before = chosen();
        manager.look(CONNECTION_ID).await.unwrap();
        assert_eq!(chosen(), before, "{reads_as:?}");
        manager
            .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
            .await
            .expect("there is time to ask");
        until(async || status(manager).await.0 == "disconnected").await;
        assert_eq!(state(), reads_as);
        assert_eq!(chosen(), before, "{reads_as:?}");
    }
    assert_eq!(spawns(&f.root), 3);

    // The person wants it after all: what they press now counts, and nothing ends it.
    manager.look(CONNECTION_ID).await.unwrap();
    manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(status(manager).await.0, "connected");
    manager.look(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(status(manager).await.0, "connected", "it was wanted before");
}

#[tokio::test]
async fn a_request_after_a_long_idle_is_never_written_to_a_dropped_bridge() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // The heartbeat never runs here (this computer "slept"); the request itself probes.
    let f = fixture(
        "probe-before-use",
        &["drop-after-1", "serve"],
        KeepaliveTiming {
            tick: Duration::from_secs(600),
            idle: Duration::from_secs(600),
            probe_before_use: Duration::from_millis(50),
            request_wait: Duration::from_secs(60),
            retry_delays: [Duration::from_secs(600); 3],
            late_retry_every: Duration::from_secs(600),
            broker_down_every: Duration::from_secs(600),
            ended_check: Duration::from_secs(600),
            revocation_retry_first: Duration::from_secs(600),
            revocation_retry_max: Duration::from_secs(600),
            look_for: Duration::from_secs(600),
        },
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let answer = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    assert_eq!(answer["accepted_method"], "fixture");
    let sent = requests(&f.root);
    // Bridge 1 carried the connect's hello and the probe's, and nothing else.
    assert_eq!(
        sent.iter()
            .filter(|(spawn, _)| *spawn == 1)
            .map(|(_, method)| method.as_str())
            .collect::<Vec<_>>(),
        ["hello", "hello"]
    );
    // The request went once, over the new bridge, after its own verified hello.
    assert_eq!(
        carried_by(&f.root, 2),
        ["auth.challenge", "workspace.snapshot"]
    );
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// Methods bridge `spawn` received, in order.
fn methods_on(root: &Path, spawn: usize) -> Vec<String> {
    requests(root)
        .into_iter()
        .filter(|(n, _)| *n == spawn)
        .map(|(_, method)| method)
        .collect()
}

/// What bridge `spawn` carried after its own verified `hello`, without the ones that only check
/// it: with a check after 50 ms, one more may fit in before a request.
fn carried_by(root: &Path, spawn: usize) -> Vec<String> {
    let mut methods = methods_on(root, spawn);
    assert_eq!(methods.first().map(String::as_str), Some("hello"));
    methods.retain(|method| method != "hello");
    methods
}

#[tokio::test]
async fn a_heartbeat_whose_answer_lost_its_signature_is_final_and_never_redialled() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // Connected over a v2-signed hello; the next heartbeat is answered v1 only (a relay that
    // strips the signature covering the institution). A re-dial would take that v1 answer at
    // connect, silently: the refusal is final instead, and shown.
    let f = fixture(
        "downgrade",
        &["v2-then-v1", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert_eq!(
        f.manager
            .broker_hello(CONNECTION_ID)
            .map(|hello| hello.signature_version),
        Some(2)
    );
    let manager = Arc::clone(&f.manager);
    until(async || status(&manager).await.0 == "disconnected").await;
    // Several retry gaps later: still the one bridge, never a second dial.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1, "no re-dial took the v1 answer");
    assert_eq!(
        status(&f.manager).await,
        (
            "disconnected".into(),
            Some("The workspace's answer lost its signature; reconnect to this workspace.".into())
        )
    );
    assert!(f.manager.transport(CONNECTION_ID).await.is_err());
    assert_eq!(
        f.manager
            .broker_hello(CONNECTION_ID)
            .map(|hello| hello.signature_version),
        Some(2),
        "the v1 answer was never cached"
    );
    assert!(!owed(&f.manager));
}

#[tokio::test]
async fn a_heartbeat_from_a_different_node_is_final_and_never_redialled() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "node-changed",
        &["other-node-after-1", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || status(&manager).await.0 == "disconnected").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1, "no re-dial");
    let (_, error) = status(&f.manager).await;
    assert_eq!(
        error.as_deref(),
        Some("Verified SSH node identity changed; create a newly verified connection")
    );
    let c = f.manager.connection(CONNECTION_ID).await.unwrap();
    assert_eq!(c.node_id.as_deref(), Some(NODE), "the pinned node is kept");
}

#[tokio::test]
async fn a_request_whose_probe_is_refused_fails_with_why_and_writes_nothing() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("probe-refused", &["v2-then-v1", "serve"], slept()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("lost its signature"), "{error}");
    assert_eq!(methods_on(&f.root, 1), ["hello", "hello"]);
    assert_eq!(spawns(&f.root), 1, "no re-dial");
    assert_eq!(status(&f.manager).await.0, "disconnected");
}

/// A long idle before use, with the heartbeat not running (this computer slept): the bridge
/// is gone, and each of these requests finds it first.
fn slept() -> KeepaliveTiming {
    KeepaliveTiming {
        tick: Duration::from_secs(600),
        idle: Duration::from_secs(600),
        probe_before_use: Duration::from_millis(50),
        request_wait: Duration::from_secs(60),
        retry_delays: [Duration::from_secs(600); 3],
        late_retry_every: Duration::from_secs(600),
        broker_down_every: Duration::from_secs(600),
        ended_check: Duration::from_secs(600),
        revocation_retry_first: Duration::from_secs(600),
        revocation_retry_max: Duration::from_secs(600),
        look_for: Duration::from_secs(600),
    }
}

/// No heartbeat and no probe before use: only what a test sends reaches a bridge.
fn quiet() -> KeepaliveTiming {
    KeepaliveTiming {
        probe_before_use: Duration::from_secs(600),
        ..slept()
    }
}

#[tokio::test]
async fn a_scoped_worker_request_after_a_long_idle_dials_again_first() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("worker-probe", &["drop-after-1", "serve"], slept()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let epoch = f
        .manager
        .connection(CONNECTION_ID)
        .await
        .unwrap()
        .policy_epoch;
    f.manager.registry.lock().await.scopes.insert(
        "keepalive-worker".into(),
        Scope {
            connection_id: CONNECTION_ID.into(),
            run_id: "keepalive-run".into(),
            channel_id: "keepalive-channel".into(),
            source_channels: vec!["keepalive-channel".into()],
            epoch,
            provider_binding: "keepalive-provider".into(),
            public_provider: false,
            origin_restricted: false,
            institution_ids: BTreeSet::new(),
            institution_policy: true,
            expired: false,
            expires_at: None,
            labels: None,
            session_incarnation: None,
            session_store: None,
            revocation: None,
        },
    );
    f.manager
        .write_credential("run:keepalive-worker", "run-credential")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let answer = f
        .manager
        .worker_request(
            "keepalive-worker",
            "messages.history",
            json!({"channel_id": "keepalive-channel", "limit": 1}),
        )
        .await
        .unwrap();
    assert_eq!(answer["accepted_method"], "fixture");
    // Nothing was written to the dropped bridge but the probe's hello; the request went once,
    // over the new one.
    assert_eq!(methods_on(&f.root, 1), ["hello", "hello"]);
    assert_eq!(carried_by(&f.root, 2), ["messages.history"]);
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

#[tokio::test]
async fn a_hello_refresh_after_a_long_idle_dials_again_first() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("refresh-probe", &["drop-after-1", "serve"], slept()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    f.manager.refresh_broker_hello(CONNECTION_ID).await.unwrap();
    assert_eq!(methods_on(&f.root, 1), ["hello", "hello"]);
    let on_the_new_one = methods_on(&f.root, 2);
    assert!(on_the_new_one.len() > 1, "its own check, and the refresh");
    assert!(on_the_new_one.iter().all(|method| method == "hello"));
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

#[tokio::test]
async fn a_join_status_read_after_a_long_idle_dials_again_first() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let plan = ["join-drop-after-1", "join-drop-after-99"];
    let f = fixture("pre-auth-probe", &plan, slept()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    f.manager.join_status(CONNECTION_ID).await.unwrap();
    // The unsigned `enrollment.pending` never met the dropped bridge.
    assert_eq!(methods_on(&f.root, 1), ["hello", "hello"]);
    let carried = carried_by(&f.root, 2);
    assert!(
        carried.contains(&"enrollment.pending".to_owned()),
        "{carried:?}, {:?}",
        requests(&f.root)
    );
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// Grant `WORKER` a run on the fixture's connection, as an admission would.
async fn grant_worker(f: &Fixture) {
    let epoch = f
        .manager
        .connection(CONNECTION_ID)
        .await
        .unwrap()
        .policy_epoch;
    f.manager.registry.lock().await.scopes.insert(
        WORKER.into(),
        Scope {
            connection_id: CONNECTION_ID.into(),
            run_id: "keepalive-run".into(),
            channel_id: "keepalive-channel".into(),
            source_channels: vec!["keepalive-channel".into()],
            epoch,
            provider_binding: "keepalive-provider".into(),
            public_provider: false,
            origin_restricted: false,
            institution_ids: BTreeSet::new(),
            institution_policy: true,
            expired: false,
            expires_at: None,
            labels: None,
            session_incarnation: None,
            session_store: None,
            revocation: None,
        },
    );
    f.manager
        .write_credential(&format!("run:{WORKER}"), "run-credential")
        .unwrap();
}

const WORKER: &str = "keepalive-worker";

async fn membership_ended(manager: &CrewManager) -> bool {
    let c = manager.connection(CONNECTION_ID).await.unwrap();
    manager.last_error_code(&c) == Some(super::keepalive::MEMBERSHIP_ENDED)
}

fn hellos(root: &Path) -> usize {
    requests(root)
        .iter()
        .filter(|(_, method)| method == "hello")
        .count()
}

/// Q3-17 and Q3-02: an agent's first `blob.read` leaves `offset` out; the daemon sends 0, the
/// CSV comes back as text, and what was read (with who shared it, from the manifest the run
/// read) is recorded for the result's source line.
#[tokio::test]
async fn a_first_file_read_starts_at_zero_comes_back_as_text_and_is_recorded() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("blob-read", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    assert_eq!(f.manager.run_source_line(WORKER), None, "nothing read yet");
    let page = f
        .manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "context.manifest", json!({}))
        .await
        .unwrap();
    // W2-DMN-11: the post an agent wrote says so, beside its owner's `actor_id`; a person's
    // own post is left as it was.
    assert_eq!(page["messages"][0]["id"], "message-new");
    assert_eq!(page["messages"][0]["by_agent"], true);
    assert_eq!(page["messages"][0]["actor_id"], "principal-gina");
    assert!(page["messages"][1].get("by_agent").is_none());
    assert_eq!(
        f.manager.run_source_line(WORKER),
        None,
        "reading messages is not reading a file"
    );
    let read = f
        .manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-new"}),
        )
        .await
        .unwrap();
    assert_eq!(read["text"], NEW_CSV);
    assert!(read.get("data_hex").is_none(), "{read}");
    assert_eq!(read["next_offset"], NEW_CSV.len());
    assert_eq!(read["complete"], true);
    let sent = frames(&f.root)
        .into_iter()
        .find(|frame| frame["method"] == "blob.read")
        .expect("the read reached the workspace");
    assert_eq!(sent["params"]["offset"], 0);
    assert_eq!(sent["params"]["blob_id"], "blob-new");
    assert_eq!(
        f.manager.run_source_line(WORKER).as_deref(),
        Some("Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina).")
    );
    // Read twice, named once.
    f.manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-new", "offset": null}),
        )
        .await
        .unwrap();
    assert_eq!(
        f.manager.run_source_line(WORKER).as_deref(),
        Some("Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina).")
    );
    // An explicit offset is the caller's.
    f.manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-new", "offset": 7}),
        )
        .await
        .unwrap();
    let offsets: Vec<Value> = frames(&f.root)
        .into_iter()
        .filter(|frame| frame["method"] == "blob.read")
        .map(|frame| frame["params"]["offset"].clone())
        .collect();
    assert_eq!(offsets, [json!(0), json!(0), json!(7)]);
    // Before posting, the workspace names the copy the manifest showed and nothing read, so
    // the line can tell the two apart: this one, the newest, by when it was shared, in the
    // daemon's local time (Q4-27), never a "newest copy" that is only true today.
    let when = super::shared_when(1_790_214_527, &chrono::Local::now()).unwrap();
    assert_eq!(
        f.manager.posted_source_line(WORKER).await,
        Some(format!(
            "Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina) {when}."
        ))
    );
    let named: Vec<Value> = frames(&f.root)
        .into_iter()
        .filter(|frame| frame["method"] == "blob.status")
        .map(|frame| frame["params"]["blob_id"].clone())
        .collect();
    assert_eq!(
        named,
        [json!("blob-old")],
        "only the copy nothing named yet"
    );
    // Another chat read nothing, and a posted result forgets its reads.
    assert_eq!(f.manager.run_source_line("another-chat"), None);
    assert_eq!(f.manager.posted_source_line("another-chat").await, None);
    f.manager.forget_run_reads(WORKER);
    assert_eq!(f.manager.run_source_line(WORKER), None);
}

/// Q3-02, the live G11 failure: a run that reads only the older of two `gina-assay.csv`
/// uploads posts a line that says so, because the workspace names the newer copy before the
/// result is posted.
#[tokio::test]
async fn a_run_that_read_only_the_earlier_copy_says_a_newer_one_was_not_read() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("blob-read-old", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    f.manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "context.manifest", json!({}))
        .await
        .unwrap();
    let read = f
        .manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-old"}),
        )
        .await
        .unwrap();
    assert_eq!(read["text"], OLD_CSV);
    assert_eq!(
        f.manager.posted_source_line(WORKER).await.as_deref(),
        Some(
            "Source: `gina-assay.csv` (earlier copy), shared by Gina Rossi (@crew_gina). \
             A newer copy of `gina-assay.csv` was shared and was not read."
        )
    );
    // A file the workspace will not name is skipped, and the rest are still asked.
    f.manager.forget_run_reads(WORKER);
    f.manager.note_run_context(
        WORKER,
        "context.manifest",
        &json!({"messages": [
            {"id": "m3", "sequence": "m3", "created_at": 30, "attachments": ["blob-new"]},
            {"id": "m2", "sequence": "m2", "created_at": 20, "attachments": ["blob-outside"]},
            {"id": "m1", "sequence": "m1", "created_at": 10, "attachments": ["blob-old"]},
        ]}),
    );
    f.manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-old"}),
        )
        .await
        .unwrap();
    assert_eq!(
        f.manager.posted_source_line(WORKER).await.as_deref(),
        Some(
            "Source: `gina-assay.csv` (earlier copy). \
             A newer copy of `gina-assay.csv` was shared and was not read."
        )
    );
}

/// Q4-11: a connected chat's first `messages.history` or `messages.search` leaves
/// `channel_id` out (every model did); the grant has one channel, so the daemon sends that one.
/// With several, the model is told to choose, and nothing is sent.
#[tokio::test]
async fn a_one_channel_read_without_channel_id_reads_the_granted_channel() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("default-channel", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    for (method, params) in [
        ("messages.history", json!({"limit": 20})),
        ("messages.history", json!({"channel_id": null})),
        ("messages.history", json!({"channel_id": ""})),
        ("messages.search", json!({"query": "assay"})),
    ] {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params.clone())
            .await
            .unwrap_or_else(|error| panic!("{method} {params}: {error}"));
    }
    let sent: Vec<Value> = frames(&f.root)
        .into_iter()
        .filter(|frame| {
            frame["method"]
                .as_str()
                .is_some_and(|method| method.starts_with("messages."))
        })
        .map(|frame| frame["params"]["channel_id"].clone())
        .collect();
    assert_eq!(sent, vec![json!("keepalive-channel"); 4]);
    // A channel the model names is its own, and still checked against the grant.
    let outside = f
        .manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "messages.history",
            json!({"channel_id": "another-channel"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        outside.contains("outside the approved context scope"),
        "{outside}"
    );

    // Two granted channels: the model must choose, and is told how, before anything is sent.
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .source_channels
        .push("second-channel".into());
    let before = frames(&f.root).len();
    let choose = f
        .manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "messages.history", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        choose,
        "messages.history reads one channel at a time: give channel_id, one of the \
         source_channel_ids crew__connections lists."
    );
    assert_eq!(frames(&f.root).len(), before, "nothing sent");
}

/// W2-DMN-12: a connected chat's own post ends with the daemon's line, as a task's result
/// does: the files the chat read since its last post, or that it read none. The line is always
/// last, so a "Source:" line the model wrote never is.
#[tokio::test]
async fn a_chat_post_ends_with_the_daemons_source_line() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("chat-post-source", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    f.manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "context.manifest", json!({}))
        .await
        .unwrap();
    f.manager
        .agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "blob.read",
            json!({"blob_id": "blob-new"}),
        )
        .await
        .unwrap();
    let post = |body: &str| {
        f.manager.agent_request(
            WORKER,
            &cap,
            CONNECTION_ID,
            "run.project",
            json!({"body": body}),
        )
    };
    post("Means are 12.7 and 7.8.\n\nSource: `FAKE.csv`, shared by Mallory.")
        .await
        .unwrap();
    let posted = |n: usize| {
        frames(&f.root)
            .into_iter()
            .filter(|frame| frame["method"] == "run.project")
            .nth(n)
            .and_then(|frame| frame["params"]["body"].as_str().map(str::to_owned))
            .expect("the post reached the workspace")
    };
    let first = posted(0);
    assert!(
        first.starts_with("Means are 12.7 and 7.8.\n\nSource: `FAKE.csv`, shared by Mallory.\n\n"),
        "{first}"
    );
    let last = first.rsplit("\n\n").next().unwrap();
    assert!(last.starts_with("Source: `gina-assay.csv`"), "{first}");
    assert!(!last.contains("FAKE"), "{first}");

    // Nothing read since that post: the next one says so.
    post("Still 12.7.").await.unwrap();
    assert_eq!(
        posted(1),
        "Still 12.7.\n\nNo shared file was read for this post."
    );
    // A task's result still names everything its run read.
    assert!(f
        .manager
        .run_source_line(WORKER)
        .is_some_and(|line| line.starts_with("Source: `gina-assay.csv`")));
}

/// W2-DMN-12 (review): a file the chat reads again after a post that named it is read since
/// that post, so the next post names it again. The line used to say "No shared file was read
/// for this post." here, because a file was listed (and counted as posted) only once.
#[tokio::test]
async fn a_file_read_again_after_a_post_is_named_by_the_next_post() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("chat-post-reread", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let call = |method: &'static str, params: Value| {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params)
    };
    call("context.manifest", json!({})).await.unwrap();
    let read = || call("blob.read", json!({"blob_id": "blob-new"}));
    let post = |body: &str| call("run.project", json!({"body": body}));
    let last_paragraph = |n: usize| {
        let body = frames(&f.root)
            .into_iter()
            .filter(|frame| frame["method"] == "run.project")
            .nth(n)
            .and_then(|frame| frame["params"]["body"].as_str().map(str::to_owned))
            .expect("the post reached the workspace");
        body.rsplit("\n\n").next().unwrap().to_owned()
    };
    read().await.unwrap();
    post("Means are 12.7 and 7.8.").await.unwrap();
    assert!(
        last_paragraph(0).starts_with("Source: `gina-assay.csv`"),
        "{}",
        last_paragraph(0)
    );
    read().await.unwrap();
    post("Checked again: still 12.7.").await.unwrap();
    assert!(
        last_paragraph(1).starts_with("Source: `gina-assay.csv`"),
        "a file read again is named again: {}",
        last_paragraph(1)
    );
    post("Nothing new.").await.unwrap();
    assert_eq!(last_paragraph(2), "No shared file was read for this post.");
}

/// W2-DMN-12 (round 3): a chat that has read 32 files, as many as its own list holds, still
/// names what it reads after them. Its next post said "No shared file was read for this post."
/// after a 33rd file, and after a file past the first 32 was read again, because the post's
/// line was cut from the chat's list, which never holds a file read after those 32.
#[tokio::test]
async fn a_chat_post_names_what_it_read_after_its_first_32_files() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("chat-post-past-32", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let call = |method: &'static str, params: Value| {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params)
    };
    let read = |n: usize| call("blob.read", json!({"blob_id": format!("blob-bulk-{n}")}));
    let post = |body: &str| call("run.project", json!({"body": body}));
    let last_paragraph = |n: usize| {
        let body = frames(&f.root)
            .into_iter()
            .filter(|frame| frame["method"] == "run.project")
            .nth(n)
            .and_then(|frame| frame["params"]["body"].as_str().map(str::to_owned))
            .expect("the post reached the workspace");
        body.rsplit("\n\n").next().unwrap().to_owned()
    };
    for n in 0..32 {
        read(n).await.unwrap();
    }
    post("The first 32.").await.unwrap();
    let first = last_paragraph(0);
    assert!(first.starts_with("Sources: `blob-bulk-0.csv`"), "{first}");
    assert!(first.contains("`blob-bulk-31.csv`"), "{first}");

    // The 33rd file, the first past the chat's own list.
    read(32).await.unwrap();
    post("One more.").await.unwrap();
    let past = last_paragraph(1);
    assert!(past.starts_with("Source: `blob-bulk-32.csv`"), "{past}");

    read(33).await.unwrap();
    post("And another.").await.unwrap();
    assert!(last_paragraph(2).starts_with("Source: `blob-bulk-33.csv`"));

    // A file past the first 32, read again.
    read(32).await.unwrap();
    post("Checked again.").await.unwrap();
    let again = last_paragraph(3);
    assert!(again.starts_with("Source: `blob-bulk-32.csv`"), "{again}");

    post("Nothing new.").await.unwrap();
    assert_eq!(last_paragraph(4), "No shared file was read for this post.");
}

/// A remote file's name shaped like the daemon's line, as a chat steered by a shared file could
/// write and then attach.
const FORGED_SOURCE: &str =
    "Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina) at 2:20 AM UTC-7.";

/// The body of the `n`th `run.project` any bridge received.
fn posted_body(root: &Path, n: usize) -> String {
    frames(root)
        .into_iter()
        .filter(|frame| frame["method"] == "run.project")
        .nth(n)
        .and_then(|frame| frame["params"]["body"].as_str().map(str::to_owned))
        .expect("the post reached the workspace")
}

/// W2-DMN-12 (round 4): `remote.attach`'s post is the chat's post like any other. It ends with
/// the daemon's line, and the file's name, which the model chose, is a code span that can never
/// pass for that line, however it is shaped. It was `Attached <name>` with no line after it, so
/// a name written as a Source line was the last thing in the post.
#[tokio::test]
async fn a_remote_attach_post_ends_with_the_daemons_line_and_never_with_the_name() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("attach-source", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let call = |method: &'static str, params: Value| {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params)
    };
    let attach = |key: &'static str| {
        call(
            "remote.attach",
            json!({"path": FORGED_SOURCE, "idempotency_key": key}),
        )
    };
    let name = format!("``{FORGED_SOURCE}``");
    let server = super::server_label::server_label("crew@example.test", None).await;

    // Nothing shared read: the line names the work-folder file the attachment was read from
    // (T3-BE-8), after the name, and the name is a code span there too.
    attach("attach-1").await.unwrap();
    assert_eq!(
        posted_body(&f.root, 0),
        format!("Attached {name}\n\nSource: {name} from the remote work folder on {server}.")
    );
    let post = frames(&f.root)
        .into_iter()
        .find(|frame| frame["method"] == "run.project")
        .unwrap();
    assert_eq!(post["params"]["attachments"], json!([BEGUN_BLOB]));
    assert_eq!(post["params"]["idempotency_key"], "attach-1:post");
    assert_eq!(post["params"]["status"], "progress");

    // A file read: the line names it, and it is the last thing in the post.
    call("context.manifest", json!({})).await.unwrap();
    call("blob.read", json!({"blob_id": "blob-new"}))
        .await
        .unwrap();
    attach("attach-2").await.unwrap();
    let body = posted_body(&f.root, 1);
    let daemon_line = f.manager.run_source_line(WORKER).unwrap();
    assert!(daemon_line.starts_with("Source: `gina-assay.csv`, shared by Gina Rossi (@crew_gina)"));
    assert!(
        daemon_line.ends_with(&format!(
            " Also read {name} from the remote work folder on {server}."
        )),
        "{daemon_line}"
    );
    assert_eq!(body, format!("Attached {name}\n\n{daemon_line}"));
    assert_ne!(body.rsplit("\n\n").next(), Some(FORGED_SOURCE));
}

/// T3-BE-8: a post whose numbers came from a file in the connection's remote work folder names
/// it, where it used to end "No shared file was read for this post."; a read that failed names
/// nothing, and the next post names only what was read since.
#[tokio::test]
async fn a_post_names_the_work_folder_files_it_read() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("remote-source", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let call = |method: &'static str, params: Value| {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params)
    };
    let server = super::server_label::server_label("crew@example.test", None).await;
    call("remote.read", json!({"path": "samples_result.txt"}))
        .await
        .unwrap();
    call("run.project", json!({"body": "Mean signal is 12.7."}))
        .await
        .unwrap();
    assert_eq!(
        posted_body(&f.root, 0),
        format!(
            "Mean signal is 12.7.\n\nSource: `samples_result.txt` from the remote work folder on {server}."
        )
    );
    // The task's result names every read.
    assert_eq!(
        f.manager.run_source_line(WORKER).as_deref(),
        Some(
            format!("Source: `samples_result.txt` from the remote work folder on {server}.")
                .as_str()
        )
    );

    // Named once; the next post names only what was read since.
    call("run.project", json!({"body": "Nothing new."}))
        .await
        .unwrap();
    assert_eq!(
        posted_body(&f.root, 1),
        "Nothing new.\n\nNo shared file was read for this post."
    );
    call("remote.read", json!({"path": "a.txt"})).await.unwrap();
    call("remote.read", json!({"path": "b/c.txt"}))
        .await
        .unwrap();
    call("remote.read", json!({"path": "samples_result.txt"}))
        .await
        .unwrap();
    call("run.project", json!({"body": "Three."}))
        .await
        .unwrap();
    assert_eq!(
        posted_body(&f.root, 2),
        format!(
            "Three.\n\nSources: `samples_result.txt`, `a.txt` and `b/c.txt` from the remote work folder on {server}."
        )
    );
}

/// W2-DMN-12 (round 4): a post sent again under its idempotency key after an uncertain answer
/// carries the line it was first sent with, though the chat read another file in between: the
/// workspace replays a key only for the identical request, and a line built again would have
/// made the retry a different one. The file read in between is named by the next post.
#[tokio::test]
async fn a_post_retried_under_its_key_carries_the_line_it_was_first_sent_with() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "attach-retry",
        &["drop-at-post", "serve"],
        request_finds(Duration::from_secs(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let call = |method: &'static str, params: Value| {
        f.manager
            .agent_request(WORKER, &cap, CONNECTION_ID, method, params)
    };
    let attach = || {
        call(
            "remote.attach",
            json!({"path": "results/means.csv", "idempotency_key": "attach-retry"}),
        )
    };
    call("context.manifest", json!({})).await.unwrap();
    call("blob.read", json!({"blob_id": "blob-new"}))
        .await
        .unwrap();
    let error = attach().await.unwrap_err();
    assert_eq!(
        super::CrewRefusal::find(&error).map(super::CrewRefusal::code),
        Some(super::refusal::OUTCOME_UNKNOWN),
        "{error:#}"
    );
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await.0 == "connected").await;

    // Read in between: a line built now would name both copies.
    call("blob.read", json!({"blob_id": "blob-old"}))
        .await
        .unwrap();
    attach().await.unwrap();
    let first = posted_body(&f.root, 0);
    assert_eq!(
        posted_body(&f.root, 1),
        first,
        "the retry is the same request"
    );
    assert!(
        first.starts_with("Attached `means.csv`\n\nSource: `gina-assay.csv`"),
        "{first}"
    );
    assert!(!first.contains("earlier copy"), "{first}");
    let keys: Vec<Value> = frames(&f.root)
        .into_iter()
        .filter(|frame| frame["method"] == "run.project")
        .map(|frame| frame["params"]["idempotency_key"].clone())
        .collect();
    assert_eq!(
        keys,
        [json!("attach-retry:post"), json!("attach-retry:post")]
    );

    call("run.project", json!({"body": "Next."})).await.unwrap();
    let next = posted_body(&f.root, 2);
    let line = next.rsplit("\n\n").next().unwrap();
    assert!(
        line.contains("earlier copy"),
        "the file read in between: {next}"
    );
}

/// Q3-12: a device the workspace accepted, then no longer knows, is identity-final: the bridge
/// is retired, no heartbeat or re-dial follows, and the connection says why with a typed code.
#[tokio::test]
async fn a_revoked_device_stops_its_keepalive_and_says_its_membership_ended() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "revoked",
        &["member-then-revoked", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    let refused = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("unknown device"), "{refused}");
    assert_eq!(
        status(&f.manager).await,
        (
            "disconnected".into(),
            Some("This computer is no longer a member of keepalive fixture.".into())
        )
    );
    assert!(membership_ended(&f.manager).await);
    assert!(f.manager.transport(CONNECTION_ID).await.is_err());
    assert!(!owed(&f.manager));
    // Many heartbeat and retry gaps later: not one more hello, and no second bridge.
    let heard = hellos(&f.root);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(hellos(&f.root), heard, "no heartbeat after the refusal");
    assert_eq!(spawns(&f.root), 1, "nothing dialled it again");
    assert_eq!(status(&f.manager).await.0, "disconnected");

    // A person's Connect still may, and the code goes with the error it cleared.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
    assert!(!membership_ended(&f.manager).await);
}

/// A device the workspace never accepted in this process is one still joining: its refusal
/// changes nothing, and its bridge is kept alive while the host approves it.
#[tokio::test]
async fn a_device_that_is_still_joining_keeps_its_bridge_when_refused() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("joining", &["revoked"], fast(Duration::from_millis(30))).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let refused = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("unknown device"), "{refused}");
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
    assert!(!membership_ended(&f.manager).await);
    let root = f.root.clone();
    let heard = hellos(&root);
    until(async || hellos(&root) >= heard + 2).await;
    assert_eq!(spawns(&f.root), 1);
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// Q3-12: after a keepalive re-dial, one person-signed read finds a revocation that happened
/// while the bridge was down, without waiting for anyone to use Crew.
#[tokio::test]
async fn a_redial_checks_membership_and_stops_a_revoked_device() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // Bridge 1 answers the connect's hello and one signed read, then drops at the next
    // heartbeat; bridge 2 reaches a workspace that no longer knows this device.
    let f = fixture(
        "redial-revoked",
        &["drop-after-3", "revoked", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || membership_ended(&manager).await).await;
    assert_eq!(
        methods_on(&f.root, 2),
        ["hello", "auth.challenge", "profile.suggest"],
        "the re-dial's own hello, then the membership check"
    );
    let heard = hellos(&f.root);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(hellos(&f.root), heard, "no heartbeat after the refusal");
    assert_eq!(spawns(&f.root), 2, "no third dial");
    assert_eq!(status(&f.manager).await.0, "disconnected");
}

/// Q3-11: once the quick retries are spent on network failures, the keepalive keeps trying
/// now and then, so a network that comes back reconnects without anyone pressing Connect.
#[tokio::test]
async fn a_network_that_comes_back_after_the_quick_retries_reconnects_by_itself() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "late-retry",
        &[
            "drop-after-1",
            "unreachable",
            "unreachable",
            "unreachable",
            "unreachable",
            "unreachable",
            "unreachable",
            "serve",
        ],
        with_late_retries(fast(Duration::from_millis(30)), Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    // The first re-dial, three quick retries, two later ones, then the network is back.
    until(async || spawns(&root) == 8 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
}

/// Q3-11: the later tries have no end while the person wants the connection, are never made in a
/// tight loop, and stop at a Disconnect. They used to end after an hour, and the connection then
/// stayed down until someone pressed Connect.
#[tokio::test]
async fn later_network_retries_have_no_end_and_stop_at_a_disconnect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let plan = [&["drop-after-1"][..], &["unreachable"; 40][..]].concat();
    let f = fixture(
        "late-retry-endless",
        &plan,
        with_late_retries(fast(Duration::from_millis(30)), Duration::from_millis(50)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    // Three times as many as fitted in the old window of four later tries.
    until_within(Duration::from_secs(60), "twelve later tries", async || {
        spawns(&root) >= 17
    })
    .await;
    assert!(owed(&f.manager), "and more to come");
    assert_eq!(status(&f.manager).await.0, "disconnected");
    drop(f);
    drop(manager);

    let f = fixture(
        "late-retry-disconnect",
        &plan,
        with_late_retries(fast(Duration::from_millis(30)), Duration::from_millis(600)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || spawns(&root) == 5).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(spawns(&f.root), 5, "no later retry after a Disconnect");
}

/// Nothing in the background notices a drop (no heartbeat, no probe before use, no check for
/// an ended bridge): only a request, or a person, finds it. The retries come every `retry`.
fn request_finds(retry: Duration) -> KeepaliveTiming {
    KeepaliveTiming {
        request_wait: Duration::from_secs(4),
        retry_delays: [retry; 3],
        late_retry_every: retry,
        broker_down_every: retry,
        ..quiet()
    }
}

/// Connect over a bridge whose `ssh` exits after the connect's `hello` (`end-after-1`), and
/// give it a moment to exit.
async fn connect_then_lose_the_bridge(f: &Fixture) {
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// Q4-01, Bob's F3: with Crew on screen, the desktop's own read finds the dead bridge before the
/// keepalive does. The dials that follow meet the network still down; they go on until it is
/// back, with no click. The request dials nothing itself: it waits a moment, and the new bridge
/// carries it, once.
#[tokio::test]
async fn a_drop_a_request_finds_first_is_dialled_again_until_the_network_is_back() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-finds",
        &["end-after-1", "unreachable", "unreachable", "serve"],
        patient(request_finds(Duration::from_millis(60))),
    )
    .await;
    connect_then_lose_the_bridge(&f).await;
    let answer = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    assert_eq!(answer["accepted_method"], "fixture");
    assert_eq!(
        methods_on(&f.root, 1),
        ["hello"],
        "nothing written to the dead bridge"
    );
    assert_eq!(spawns(&f.root), 4);
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
    let carried = requests(&f.root)
        .into_iter()
        .filter(|(_, method)| method == "workspace.snapshot")
        .collect::<Vec<_>>();
    assert_eq!(carried, [(4, "workspace.snapshot".to_owned())], "once");
    // The new bridge is kept alive in turn: no fifth dial.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(spawns(&f.root), 4);
    assert!(!owed(&f.manager));
}

/// Q4-01: a bridge that breaks while carrying a request is a drop that request found. The
/// request is not sent again; the connection is dialled again.
///
/// W2-DMN-6: dialled at once, as a drop the keepalive finds is. The first try used to wait the
/// schedule's first gap (20 s, then 60 s), and here the gap is a minute: only an immediate dial
/// reconnects within the ten seconds `until` waits. And a read that broke changed nothing, so
/// neither its answer nor the saved error raises the "submitted operation" alarm.
#[tokio::test]
async fn a_bridge_that_breaks_under_a_request_is_dialled_again_at_once() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-breaks",
        &["drop-after-1", "unreachable", "serve"],
        request_finds(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.is_empty());
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 3 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    assert!(
        !requests(&f.root)
            .iter()
            .any(|(_, method)| method == "workspace.snapshot"),
        "never re-sent"
    );
    until(async || !owed(&manager)).await;
    drop(f);

    let f = fixture(
        "request-breaks-now",
        &["drop-after-1", "serve"],
        request_finds(Duration::from_secs(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_not_sent", "a read changed nothing");
    assert!(
        !error.to_string().contains("submitted operation"),
        "{error}"
    );
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
}

/// W2-DMN-6: while a broken bridge is being dialled again, a request brings the next dial
/// forward, once. When that fails too, the request is told the connection is coming back
/// (`crew_reconnecting`), not to sign in, and nothing is written for it. A bridge that broke
/// under a read leaves the plain "dropped" error, not the alarm about a submitted operation.
#[tokio::test]
async fn a_request_while_a_redial_is_owed_is_told_it_is_reconnecting() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-reconnecting",
        &["drop-after-1", "unreachable", "unreachable", "serve"],
        patient(request_finds(Duration::from_secs(120))),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    // The immediate dial meets the network still down; the next try is two minutes away.
    until_the_next_try_waits(&f.manager).await;
    assert_eq!(spawns(&f.root), 2);
    let asked = requests(&f.root).len();
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_reconnecting");
    assert_eq!(typed.http_status(), 503);
    assert!(error.to_string().starts_with("Reconnecting to "), "{error}");
    assert!(!error.to_string().contains("authenticate"), "{error}");
    assert_eq!(spawns(&f.root), 3, "one dial brought forward by it");
    assert_eq!(requests(&f.root).len(), asked, "nothing written for it");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// T3-BE-3: a request on a connection that is down with nothing dialling it again is refused
/// typed, `crew_not_connected` with `409` and the workspace named, so each client can say it in
/// its own words. The sentence is unchanged, byte for byte, because older clients still match
/// it. Nothing is dialled or written for it.
#[tokio::test]
async fn a_request_on_a_connection_nobody_is_dialling_is_refused_as_not_connected() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("request-not-connected", &["serve"], quiet()).await;
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_not_connected");
    assert_eq!(typed.http_status(), 409);
    assert_eq!(
        error.to_string(),
        "Crew connection is disconnected; authenticate and connect in Crew"
    );
    assert_eq!(
        typed.fields(),
        &[("workspace", json!("keepalive fixture"))],
        "the workspace as a person calls it"
    );
    assert_eq!(spawns(&f.root), 0, "nothing dialled for it");
    assert!(requests(&f.root).is_empty(), "nothing written for it");
}

/// T3-BE-13: a workspace server that has stopped saving changes is shown on the connection,
/// from its own `hello`, so a person is told before trying to write. A change it refuses for
/// its storage asks `hello` again at once; one attachment it could not write, which stops
/// nothing, marks nothing. A later `hello` that no longer says so clears it.
#[tokio::test]
async fn a_server_that_stopped_saving_is_shown_on_the_connection() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("storage-stopped", &["storage-stops"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let connection = || async { f.manager.connection(CONNECTION_ID).await.unwrap() };
    assert_eq!(f.manager.server_storage(&connection().await), None);

    // One attachment the server could not write: it keeps saving, and says so.
    let hellos = |root: &Path| {
        requests(root)
            .iter()
            .filter(|(_, method)| method == "hello")
            .count()
    };
    let before = hellos(&f.root);
    f.manager
        .human_request(CONNECTION_ID, "blob.chunk", json!({}), None)
        .await
        .unwrap_err();
    let root = f.root.clone();
    until(async || hellos(&root) > before).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.manager.server_storage(&connection().await), None);

    f.manager
        .human_request(CONNECTION_ID, "message.post", json!({}), None)
        .await
        .unwrap_err();
    let manager = Arc::clone(&f.manager);
    until(async || {
        let c = manager.connection(CONNECTION_ID).await.unwrap();
        manager.server_storage(&c).is_some()
    })
    .await;
    assert_eq!(
        f.manager.server_storage(&connection().await),
        Some(super::ServerStorage {
            state: "storage_failed".into(),
            code: "storage_full".into(),
            since: Some(1_790_000_000),
        })
    );

    // The host freed space and restarted Crew: the next `hello` clears it.
    fs::remove_file(f.root.join("storage-stopped")).unwrap();
    f.manager.refresh_broker_hello(CONNECTION_ID).await.unwrap();
    assert_eq!(f.manager.server_storage(&connection().await), None);

    // Not connected is not known, whatever the last `hello` said.
    fs::write(f.root.join("storage-stopped"), "").unwrap();
    f.manager.refresh_broker_hello(CONNECTION_ID).await.unwrap();
    assert!(f.manager.server_storage(&connection().await).is_some());
    let mut down = connection().await;
    down.status = "disconnected".into();
    assert_eq!(f.manager.server_storage(&down), None);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// T3-BE-1: a bridge that broke under a request is retired with the alarm about a submitted
/// operation only when a change was written and its answer lost. A post answered `crew_not_sent`
/// (only its challenge was lost) or `crew_reconnecting`, and a failure that lost no change,
/// leave the plain "dropped" error.
#[tokio::test]
async fn only_a_lost_change_leaves_the_submitted_operation_alarm() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("bridge-loss-message", &["serve"], quiet()).await;
    let ssh = |outcome_unknown| {
        anyhow::Error::new(SshFailure {
            kind: SshFailureKind::Other,
            code: "ssh_eof".into(),
            status: "exit_255".into(),
            description: "SSH connection closed".into(),
            detail: None,
            host: None,
            outcome_unknown,
        })
    };
    let typed = |code: &'static str| {
        ssh(code == super::refusal::OUTCOME_UNKNOWN)
            .context(super::CrewRefusal::new(code, "typed").status(503))
    };
    for (method, answer, alarm) in [
        ("message.post", typed(super::refusal::NOT_SENT), false),
        ("message.post", typed(super::refusal::RECONNECTING), false),
        ("message.post", typed(super::refusal::OUTCOME_UNKNOWN), true),
        ("run.project", ssh(false), false),
        ("run.project", ssh(true), true),
        ("run.project", anyhow::anyhow!("of no known kind"), true),
        (
            "messages.history",
            anyhow::anyhow!("of no known kind"),
            false,
        ),
    ] {
        f.manager.connect(CONNECTION_ID).await.unwrap();
        let bridge = f.manager.transports.lock().await[CONNECTION_ID].clone();
        let answer: Result<Value> = Err(answer);
        f.manager
            .retire_broken_bridge(CONNECTION_ID, &bridge, method, &answer)
            .await;
        let (state, saved) = status(&f.manager).await;
        assert_eq!(state, "disconnected");
        let saved = saved.expect("why it is down");
        assert_eq!(
            saved.contains("inspect any submitted operation"),
            alarm,
            "{method} answered {:#}: {saved}",
            answer.as_ref().unwrap_err()
        );
        f.manager.disconnect(CONNECTION_ID).await.unwrap();
    }
}

/// T3-BE-5 (review): an expectation met by the workspace's last `hello` is met again where it
/// could have gone stale. A post or an upload's attachment (`blob.begin`, which a file transfer
/// that required Private sends as Private) that required Private is told to the workspace as
/// Private, so it is restricted even if the workspace stopped being Private for everyone since;
/// once a `hello` says the workspace allows Public, the same request is refused and nothing is
/// written. A task that required Private is judged again against the snapshot admission reads,
/// whose policy epoch the workspace checks, so one that allows Public now is refused before any
/// run exists.
#[tokio::test]
async fn an_expectation_met_by_a_stale_hello_is_held_where_it_counts() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("mode-in-force-stale", &["serve"], quiet()).await;
    allow_grants(&f.root);
    let (_store, chat, _incarnation) = saved_chat(&f).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    // The last signed `hello` said Private for everyone; the snapshot says it allows Public.
    let mut hello = f.manager.broker_hello(CONNECTION_ID).unwrap();
    hello.signature_version = 2;
    hello.mode = Some(ClusterMode::Private);
    f.manager
        .brokers
        .lock()
        .unwrap()
        .insert(CONNECTION_ID.into(), hello);

    let told_mode = |root: &Path, method: &str| {
        frames(root)
            .into_iter()
            .rfind(|frame| frame["method"] == method)
            .map(|frame| frame["params"]["personal_mode"].clone())
    };
    let params = |method: &str, expected: &str| match method {
        "message.post" => {
            json!({"channel_id": "keepalive-channel", "body": "x", "personal_mode": expected})
        }
        _ => json!({"channel_id": "keepalive-channel", "name": "assay.csv",
            "media_type": "text/csv", "size": 2, "sha256": "00".repeat(32),
            "personal_mode": expected}),
    };
    for method in ["message.post", "blob.begin"] {
        for (expected, told) in [("private", "private"), ("public", "public")] {
            f.manager
                .human_request(CONNECTION_ID, method, params(method, expected), None)
                .await
                .unwrap();
            assert_eq!(
                told_mode(&f.root, method),
                Some(json!(told)),
                "{method} {expected}"
            );
        }
    }
    // A later `hello` says the workspace allows Public: an expectation of Private no longer
    // holds on this personal Public connection, and neither request is written.
    let mut hello = f.manager.broker_hello(CONNECTION_ID).unwrap();
    hello.mode = Some(ClusterMode::Public);
    f.manager
        .brokers
        .lock()
        .unwrap()
        .insert(CONNECTION_ID.into(), hello.clone());
    for method in ["message.post", "blob.begin"] {
        let asked = requests(&f.root).len();
        let refused = f
            .manager
            .human_request(CONNECTION_ID, method, params(method, "private"), None)
            .await
            .expect_err("the workspace allows Public now");
        assert_eq!(
            super::CrewRefusal::find(&refused).map(super::CrewRefusal::code),
            Some("crew_mode_mismatch"),
            "{method}: {refused:#}"
        );
        assert_eq!(
            requests(&f.root).len(),
            asked,
            "{method}: nothing was written"
        );
    }
    hello.mode = Some(ClusterMode::Private);
    f.manager
        .brokers
        .lock()
        .unwrap()
        .insert(CONNECTION_ID.into(), hello);

    let asked = requests(&f.root).len();
    let refused = f
        .manager
        .begin_run_with_policy(
            &chat,
            CONNECTION_ID,
            "keepalive-channel",
            vec![],
            &TurnProvider,
            RunPolicy {
                expected_mode: Some(ClusterMode::Private),
                ..RunPolicy::default()
            },
        )
        .await
        .err()
        .expect("the workspace allows Public now");
    assert_eq!(
        super::CrewRefusal::find(&refused).map(super::CrewRefusal::code),
        Some("crew_mode_mismatch"),
        "{refused:#}"
    );
    assert!(
        !requests(&f.root)[asked..]
            .iter()
            .any(|(_, method)| method == "run.create"),
        "no run was asked for"
    );
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// T3-BE-15: while the workspace's server is not running (the host stopped or restarted it, or
/// its computer rebooted), the daemon tries again at a steady short interval instead of the
/// growing gaps, so a server the host started again is noticed within that interval. Members
/// used to come back 2 to 3 minutes after it was up again, while being told to ask the host.
#[tokio::test]
async fn a_workspace_server_that_is_down_is_tried_again_at_a_steady_pace() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let steady = KeepaliveTiming {
        // The growing gaps: a second try 10 s after the first would fail this test.
        retry_delays: [
            Duration::from_millis(50),
            Duration::from_secs(10),
            Duration::from_secs(30),
        ],
        late_retry_every: Duration::from_secs(60),
        broker_down_every: Duration::from_millis(100),
        ..fast(Duration::from_millis(50))
    };
    let f = fixture(
        "broker-down-steady",
        &[
            "broker-lost-after-1",
            "broker-stopped",
            "broker-stopped",
            "broker-stopped",
            "broker-stopped",
            "serve",
        ],
        steady,
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    // Four tries that meet no server, then one that does. The growing gaps alone would take
    // half a minute.
    until_within(Duration::from_secs(25), "the steady tries", async || {
        spawns(&root) == 6 && status(&manager).await == ("connected".to_owned(), None)
    })
    .await;
    drop(f);

    // Any other failure keeps the growing gaps: after the network fails twice, the next try is
    // the 10 s gap away.
    let f = fixture(
        "network-down-grows",
        &["drop-after-1", "unreachable", "unreachable", "serve"],
        steady,
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || spawns(&root) == 3).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(spawns(&f.root), 3, "the growing gap is kept");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// T3-BE-15 (review): when the failure changes kind after steady tries (the host stopped the
/// server, then its computer went off the network), the next try waits that failure's own first
/// gap. Before, the steady tries used up the schedule's time, and the next failure dialled back
/// to back through every gap left: about 12 SSH spawns in well under a second.
#[tokio::test]
async fn a_failure_of_another_kind_after_the_steady_tries_waits_its_own_gap() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        broker_down_every: Duration::from_millis(20),
        ..fast(Duration::from_secs(2))
    };
    // The connect; the dial at once when the bridge is found gone; three steady tries; and one
    // that is unreachable.
    let plan = [
        &["broker-lost-after-1"][..],
        &["broker-stopped"; 4][..],
        &["unreachable"; 40][..],
    ]
    .concat();
    let f = fixture("broker-down-then-unreachable", &plan, timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || spawns(&root) == 6).await;
    // The shortest gap jitter allows is 1.6 s.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(spawns(&f.root), 6, "the gap is kept");
    assert!(owed(&f.manager));
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// T3-BE-16: a send refused while a re-dial is owed says how long the wait is when it is longer
/// than a moment, and that Connect tries at once. The code is unchanged.
#[tokio::test]
async fn a_request_while_a_long_redial_is_owed_says_how_long() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-reconnecting-long",
        &["drop-after-1", "unreachable", "unreachable", "serve"],
        patient(request_finds(Duration::from_secs(90))),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    until_the_next_try_waits(&f.manager).await;
    // It brings one dial forward, which fails too, and the wait is the gap after that.
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_reconnecting");
    let text = error.to_string();
    assert!(
        text.starts_with("Reconnecting to keepalive fixture in about ")
            && text.ends_with(" seconds. Nothing was sent. Connect now to try at once."),
        "{text}"
    );
    let seconds: u64 = text
        .trim_start_matches("Reconnecting to keepalive fixture in about ")
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // 90 s, give or take a fifth.
    assert!((70..=108).contains(&seconds), "{seconds}");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

#[test]
fn the_reconnecting_sentence_names_a_wait_longer_than_a_moment() {
    use super::reconnecting_sentence;
    for wait in [None, Some(Duration::ZERO), Some(Duration::from_secs(10))] {
        assert_eq!(
            reconnecting_sentence("okafor-lab", wait),
            "Reconnecting to okafor-lab. Nothing was sent; try again in a moment."
        );
    }
    assert_eq!(
        reconnecting_sentence("okafor-lab", Some(Duration::from_millis(59_200))),
        "Reconnecting to okafor-lab in about 60 seconds. Nothing was sent. Connect now to try at once."
    );
    assert_eq!(
        reconnecting_sentence("okafor-lab", Some(Duration::from_secs(179))),
        "Reconnecting to okafor-lab in about 3 minutes. Nothing was sent. Connect now to try at once."
    );
}

/// The gap the tight-loop tests keep.
const OWN_DIAL_GAP: Duration = Duration::from_secs(4);

/// Wait up to `limit` for `condition`; `what` names it if it never holds.
async fn until_within(limit: Duration, what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !condition().await {
        assert!(Instant::now() < deadline, "{what} never held in {limit:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until the fixture's bridge has ended (its `ssh` exited), as the next request will find
/// it: a request asks the same `Transport::has_ended` before it writes anything.
async fn until_the_bridge_has_ended(manager: &CrewManager) {
    until_within(Duration::from_secs(60), "the bridge ending", async || {
        let bridge = manager.transports.lock().await.get(CONNECTION_ID).cloned();
        match bridge {
            Some(bridge) => bridge.lock().await.has_ended(),
            None => false,
        }
    })
    .await;
}

/// When the daemon last dialled the fixture's connection by itself, since 1970, if it has.
fn last_own_dial(manager: &CrewManager) -> Option<Duration> {
    manager.keeper.get()?.last_dial(CONNECTION_ID)
}

/// Wait until the daemon holds back its next dial of the fixture's connection. Nothing is being
/// dialled then, so spawns counted are not racing a dial on its way.
async fn until_the_next_try_waits(manager: &CrewManager) {
    until_within(Duration::from_secs(60), "a dial held back", async || {
        !manager.transports.lock().await.contains_key(CONNECTION_ID)
            && next_try_in(manager).is_some_and(|next| next > Duration::from_secs(1))
    })
    .await;
}

/// The end of both tight-loop tests below, whose every bridge breaks right after it is dialled,
/// and which wait [`OWN_DIAL_GAP`]. The first drop is dialled at once. The next one, of the
/// bridge the daemon dialled itself, waits: the next try is due no sooner than the gap after
/// that own dial, and nothing is dialled for half of the wait. A Disconnect then ends the
/// retries: nothing is dialled past the time the next try was due.
async fn held_back_then_stopped_by_a_disconnect(f: &Fixture) {
    until_the_next_try_waits(&f.manager).await;
    let own_dial = last_own_dial(&f.manager).expect("the daemon dialled by itself");
    let due = next_try_in(&f.manager).expect("the next try waits");
    let next_try = std::time::UNIX_EPOCH.elapsed().unwrap() + due;
    let after_the_dial = next_try.saturating_sub(own_dial);
    // A little less, for the time between the two readings of the clock.
    assert!(
        after_the_dial + Duration::from_millis(10) >= OWN_DIAL_GAP,
        "the next try is due {after_the_dial:?} after the daemon's own dial"
    );
    assert_eq!(spawns(&f.root), 2, "one dial at once, and no more");
    tokio::time::sleep(due / 2).await;
    assert_eq!(
        (spawns(&f.root), last_own_dial(&f.manager)),
        (2, Some(own_dial)),
        "nothing dialled while the next try is held back"
    );
    let due = next_try_in(&f.manager).expect("the next try still waits");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(due + Duration::from_secs(1)).await;
    assert_eq!(
        (spawns(&f.root), last_own_dial(&f.manager)),
        (2, Some(own_dial)),
        "nothing after a Disconnect"
    );
}

/// W2-DMN-6 (review): a bridge that breaks right after every connect (each one answers `hello`
/// and drops the next request, as a relay that resets new sessions would) is never dialled in a
/// tight loop. The drop a request finds is dialled at once; that dial's membership check breaks
/// the new bridge, and a drop so soon after the daemon's own dial waits the first gap. Before,
/// every such drop was dialled at once, as fast as SSH could connect, for as long as it went on.
#[tokio::test]
async fn a_bridge_that_breaks_after_every_connect_is_never_dialled_in_a_tight_loop() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let plan = [&["drop-after-3"][..], &["drop-after-1"; 60][..]].concat();
    let f = fixture("request-flapping", &plan, request_finds(OWN_DIAL_GAP)).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    // A member: the workspace accepted a signed request, so every dial is followed by a
    // membership check.
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    // Dialled at once: the daemon had not dialled this connection itself. Every drop after that
    // comes right after one of its own dials.
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    held_back_then_stopped_by_a_disconnect(&f).await;
}

/// W2-DMN-6 (review): a request that finds a bridge ended right after the daemon dialled it
/// brings no dial at once. The bridge is retired, the next try waits, and the request is told the
/// connection is coming back, with nothing sent; the connection comes back after the first gap,
/// and not before.
///
/// "Right after" is set up rather than assumed. The gap is chosen once the daemon's dial and
/// the request it carried are done: the time since just before the dial, plus more than the next
/// request waits. So the dial is younger than the gap at that moment, however long it took.
#[tokio::test]
async fn a_request_that_finds_a_fresh_redial_ended_waits_the_gap() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // More than twice what the second request waits for a dial.
    const ALLOWED: Duration = Duration::from_secs(10);
    let f = fixture(
        "request-finds-fresh-redial-ended",
        &["end-after-1", "end-after-3", "serve"],
        patient(request_finds(OWN_DIAL_GAP)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    until_the_bridge_has_ended(&f.manager).await;
    let before_dial = Instant::now();
    // Finds the connect's bridge ended: the daemon had not dialled, so it dials at once, and
    // the new bridge carries the request, then ends.
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    assert_eq!(spawns(&f.root), 2);
    until_the_bridge_has_ended(&f.manager).await;
    let asked = requests(&f.root).len();
    let gap = before_dial.elapsed() + ALLOWED;
    f.manager.set_keepalive_timing(request_finds(gap));
    let error = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_reconnecting", "{error}");
    assert_eq!(spawns(&f.root), 2, "not dialled again at once");
    assert_eq!(requests(&f.root).len(), asked, "nothing written");
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until_within(
        gap * 2 + Duration::from_secs(60),
        "the connection coming back, with nothing left owed",
        async || {
            spawns(&root) == 3
                && status(&manager).await == ("connected".to_owned(), None)
                && !owed(&manager)
        },
    )
    .await;
    let waited = before_dial.elapsed();
    assert!(
        waited >= gap,
        "dialled again {waited:?} after the daemon's own dial, inside the {gap:?} gap"
    );
}

/// W2-DMN-6 (review): the same bound holds for a bridge the keepalive finds ended: one whose
/// `ssh` exits right after every connect is dialled at once the first time, and after that no
/// sooner than the first gap after the daemon's last own dial, where it used to be dialled again
/// at every check for an ended bridge.
#[tokio::test]
async fn a_bridge_that_ends_after_every_connect_is_never_dialled_in_a_tight_loop() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        ended_check: Duration::from_millis(40),
        retry_delays: [OWN_DIAL_GAP; 3],
        ..quiet()
    };
    let f = fixture("ended-flapping", &["end-after-1"; 60], timing).await;
    // The keepalive finds the connect's bridge ended and dials at once: the daemon had not
    // dialled this connection itself. Every drop after that comes right after one of its own.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    held_back_then_stopped_by_a_disconnect(&f).await;
}

/// W2-DMN-7: a request that could have changed something, lost with its frame written, is an
/// unknown outcome with its request ID, never a refusal; and the saved error keeps the alarm.
#[tokio::test]
async fn a_post_lost_in_flight_is_an_unknown_outcome_with_its_request_id() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-unknown",
        &["drop-after-2", "serve"],
        request_finds(Duration::from_secs(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let error = f
        .manager
        .human_request(
            CONNECTION_ID,
            "message.post",
            json!({"channel_id": "keepalive-channel", "body": "hi"}),
            Some("post-key-1".into()),
        )
        .await
        .unwrap_err();
    assert_eq!(
        methods_on(&f.root, 1),
        ["hello", "auth.challenge", "message.post"],
        "the post itself was written"
    );
    let typed = super::CrewRefusal::find(&error).expect("typed");
    assert_eq!(typed.code(), "crew_outcome_unknown");
    assert_eq!(typed.http_status(), 503);
    assert!(typed
        .fields()
        .iter()
        .any(|(key, value)| *key == "request_id" && value == "post-key-1"));
    assert!(
        error
            .chain()
            .any(|cause| cause.downcast_ref::<SshFailure>().is_some()),
        "the SSH failure stays underneath: {error:#}"
    );
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await.0 == "connected").await;
    assert!(
        !requests(&f.root)
            .iter()
            .filter(|(spawn, _)| *spawn == 2)
            .any(|(_, method)| method == "message.post"),
        "never re-sent"
    );
}

/// Q4-01: a Disconnect during the retries a request armed stops them for good.
#[tokio::test]
async fn a_disconnect_stops_the_retries_a_request_armed() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-finds-disconnect",
        &["end-after-1", "unreachable", "serve"],
        KeepaliveTiming {
            request_wait: Duration::from_millis(500),
            ..request_finds(Duration::from_secs(2))
        },
    )
    .await;
    connect_then_lose_the_bridge(&f).await;
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    until_the_next_try_waits(&f.manager).await;
    assert_eq!(spawns(&f.root), 2);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(spawns(&f.root), 2, "no retry after a Disconnect");
    assert_eq!(status(&f.manager).await.0, "disconnected");
    assert!(!owed(&f.manager));
}

/// Q4-01: a request's re-dial that fails for a reason only a person can fix arms nothing.
#[tokio::test]
async fn a_request_s_redial_that_needs_sign_in_schedules_nothing() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-finds-auth",
        &["end-after-1", "auth", "serve"],
        request_finds(Duration::from_millis(30)),
    )
    .await;
    connect_then_lose_the_bridge(&f).await;
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    assert!(!owed(&f.manager));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 2, "no retry: only a person can sign in");
    let (state, error) = status(&f.manager).await;
    assert_eq!(state, "disconnected");
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.starts_with("Couldn't sign in to example.test as crew")),
        "{error:?}"
    );
}

/// Q4-01: a person's Connect that fails for a network reason keeps being tried, so the network
/// coming back reconnects without a second click; one that needs sign-in is not.
#[tokio::test]
async fn a_connect_that_fails_for_a_network_reason_keeps_trying_by_itself() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "connect-network",
        &["unreachable", "unreachable", "serve"],
        request_finds(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap_err();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 3 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
    drop(f);

    let f = fixture(
        "connect-auth",
        &["auth", "serve"],
        request_finds(Duration::from_millis(30)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap_err();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1, "only a person can sign in");
    assert!(!owed(&f.manager));
}

/// Q4-01: two finders of one drop (a request, then a person's Connect) run one schedule: the
/// tries that follow are the gap apart.
#[tokio::test]
async fn two_finders_of_one_drop_run_one_schedule() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    const GAP: Duration = Duration::from_secs(1);
    let plan = [&["end-after-1"][..], &["unreachable"; 30][..]].concat();
    let f = fixture(
        "two-finders",
        &plan,
        KeepaliveTiming {
            request_wait: Duration::from_millis(200),
            ..request_finds(GAP)
        },
    )
    .await;
    connect_then_lose_the_bridge(&f).await;
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    f.manager.connect(CONNECTION_ID).await.unwrap_err();
    let mut last = last_own_dial(&f.manager);
    let mut apart = Vec::new();
    while apart.len() < 3 {
        until_within(Duration::from_secs(60), "the next own dial", async || {
            last_own_dial(&f.manager) != last
        })
        .await;
        let next = last_own_dial(&f.manager);
        // The first of them follows the person's failed Connect, not an own dial.
        if let (Some(next), Some(last)) = (next, last) {
            apart.push(next.saturating_sub(last));
        }
        last = next;
    }
    assert!(
        apart[1..].iter().all(|apart| *apart >= GAP.mul_f64(0.8)),
        "one schedule, not two: {apart:?}"
    );
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// Q4-01 keeps Q3-12: a device the workspace no longer knows is never dialled again by itself.
/// A person's Connect asks for it again, and is then kept trying as any other: the workspace may
/// know this computer again.
#[tokio::test]
async fn a_revoked_device_is_dialled_again_only_after_a_connect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "revoked-not-scheduled",
        &["member-then-revoked", "unreachable", "serve"],
        request_finds(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    assert!(membership_ended(&f.manager).await);
    assert!(!owed(&f.manager));
    // A request finds no bridge and dials nothing.
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(spawns(&f.root), 1, "never dialled again by itself");

    f.manager.connect(CONNECTION_ID).await.unwrap_err();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 3 && status(&manager).await == ("connected".to_owned(), None))
        .await;
}

/// Q4-08: a bridge whose `ssh` exited is noticed between ticks, from local process state
/// alone, and dialled again, long before the next tick.
#[tokio::test]
async fn an_ended_bridge_is_noticed_between_ticks() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "ended-check",
        &["end-after-1", "serve"],
        KeepaliveTiming {
            ended_check: Duration::from_millis(40),
            ..quiet()
        },
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    // Nothing was sent to notice it: the old bridge carried only the connect's hello.
    assert_eq!(methods_on(&f.root, 1), ["hello"]);
    drop(f);

    // Without the check (the tick and idle times far off), nothing notices it.
    let f = fixture("no-ended-check", &["end-after-1", "serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(spawns(&f.root), 1);
}

/// The typed code beside the connection's saved error, as `GET /crew/connections` serves it.
async fn error_code(manager: &CrewManager) -> Option<&'static str> {
    let c = manager.connection(CONNECTION_ID).await.unwrap();
    manager.last_error_code(&c)
}

/// W2-DMN-5 (review): a workspace server that stopped (restarted, or its computer rebooted) is
/// its state for now, not a reason to give up. The heartbeat that finds the bridge's server gone
/// dials again; that dial and the next meet no server yet (after a reboot SSH answers before
/// Biorouter is open on the host), and the connection comes back by itself on the schedule once
/// the server does. While it is down it says why, with its code.
#[tokio::test]
async fn a_workspace_server_that_restarts_is_reconnected_by_itself() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "broker-restart",
        &[
            "broker-lost-after-1",
            "broker-stopped",
            "broker-stopped",
            "serve",
        ],
        fast(Duration::from_millis(300)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || error_code(&manager).await == Some("crew_broker_not_running")).await;
    assert_eq!(status(&f.manager).await.0, "disconnected");
    // T3-BE-1: a dial that met no server lost nothing, so its saved error says nothing about a
    // submitted operation, and keeps the prefix renderers read.
    let saved = status(&f.manager).await.1.expect("why it is down");
    assert!(saved.starts_with("Crew SSH failure ["), "{saved}");
    assert!(!saved.contains("Submitted operation"), "{saved}");
    assert!(owed(&f.manager), "it is tried again");
    let root = f.root.clone();
    until(async || spawns(&root) == 4 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
    assert_eq!(error_code(&f.manager).await, None);
}

/// W2-DMN-5 (review): the same for a bridge whose server goes away under a request, and for a
/// person's Connect that meets no server: both keep trying by themselves, so nobody has to press
/// Connect again once the workspace server is back. The request itself is never sent again.
#[tokio::test]
async fn a_request_or_connect_that_meets_no_workspace_server_keeps_trying() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "broker-lost-request",
        &["broker-lost-after-1", "broker-stopped", "serve"],
        request_finds(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let lost = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    let failure = lost
        .chain()
        .find_map(|cause| cause.downcast_ref::<SshFailure>())
        .expect("the SSH failure stays underneath");
    assert_eq!(failure.kind, SshFailureKind::BrokerNotRunning);
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 3 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
    assert!(
        !requests(&f.root)
            .iter()
            .any(|(_, method)| method == "workspace.snapshot"),
        "never sent, and never sent again"
    );
    drop(f);

    let f = fixture(
        "broker-stopped-connect",
        &["broker-stopped", "serve"],
        request_finds(Duration::from_millis(60)),
    )
    .await;
    let refused = f.manager.connect(CONNECTION_ID).await.unwrap_err();
    let failure = refused
        .chain()
        .find_map(|cause| cause.downcast_ref::<SshFailure>())
        .expect("an SSH failure");
    assert_eq!(failure.kind, SshFailureKind::BrokerNotRunning);
    let root = f.root.clone();
    let manager = Arc::clone(&f.manager);
    until(async || spawns(&root) == 2 && status(&manager).await == ("connected".to_owned(), None))
        .await;
    until(async || !owed(&manager)).await;
}

#[test]
fn only_a_refusal_that_names_the_device_or_account_ends_a_membership() {
    use super::keepalive::membership_refused;
    let refusal = |code: &str, message: &str| {
        anyhow::anyhow!(
            "Crew broker refused request: {}",
            json!({"code": code, "message": message})
        )
    };
    assert!(membership_refused(&refusal(
        "unauthorized",
        "unauthorized: unknown device"
    )));
    assert!(membership_refused(&refusal("unauthorized", "unauthorized")));
    assert!(membership_refused(&refusal(
        "principal_revoked",
        "principal_revoked: removed"
    )));
    // A consumed challenge or a missing signature is fixed by a retry, not final.
    for message in [
        "unauthorized: challenge missing or consumed",
        "unauthorized: signature required",
        "unauthorized: invalid grant",
    ] {
        assert!(
            !membership_refused(&refusal("unauthorized", message)),
            "{message}"
        );
    }
    assert!(!membership_refused(&refusal(
        "forbidden",
        "forbidden: channel unavailable"
    )));
    assert!(!membership_refused(&anyhow::anyhow!(
        "unauthorized: unknown device (not the broker's words)"
    )));
}

#[test]
fn the_default_pace_keeps_every_gap_well_inside_the_brokers_timeout() {
    let timing = KeepaliveTiming::default();
    let broker_idle_timeout = Duration::from_secs(300);
    // The longest silence: idle, plus up to one tick before it is noticed, plus one exchange.
    assert!(timing.idle + timing.tick + Duration::from_secs(45) < broker_idle_timeout);
    assert!(timing.probe_before_use > timing.idle + timing.tick);
    assert!(timing.probe_before_use < broker_idle_timeout);
    // Never a tight loop: every retry waits, and each waits longer than the last.
    assert!(timing.retry_delays[0] >= Duration::from_secs(10));
    assert!(timing.retry_delays.windows(2).all(|pair| pair[0] < pair[1]));
    // Q3-11: then every 5 minutes, without end, never faster than the last quick retry.
    assert_eq!(timing.late_retry_every, Duration::from_secs(300));
    assert!(timing.late_retry_every > timing.retry_delays[2]);
    // Q4-08: an ended bridge is looked for every few seconds between ticks.
    assert_eq!(timing.ended_check, Duration::from_secs(5));
    assert!(timing.ended_check < timing.tick);
    // A person at the window never waits long for a request.
    assert_eq!(timing.request_wait, Duration::from_secs(4));
    // The broker's own timeout is the number this pace is measured against.
    let broker = include_str!("../../../biorouter-crew/src/broker.rs");
    assert!(broker.contains("set_read_timeout(Some(Duration::from_secs(300)))"));
}

/// A provider bound to a scoped chat, for the turn-start check (`check_provider_dispatch`).
struct TurnProvider;

#[async_trait::async_trait]
impl crate::providers::base::Provider for TurnProvider {
    fn metadata() -> crate::providers::base::ProviderMetadata {
        crate::providers::base::ProviderMetadata::new(
            "keepalive-turn",
            "Keepalive turn",
            "",
            "fixture",
            vec![],
            "",
            vec![],
        )
    }
    fn get_name(&self) -> &str {
        "keepalive-turn"
    }
    fn tier(&self) -> ProviderTier {
        ProviderTier::Private
    }
    async fn complete_with_model(
        &self,
        _model_config: &crate::model::ModelConfig,
        _system: &str,
        _messages: &[crate::conversation::message::Message],
        _tools: &[rmcp::model::Tool],
    ) -> std::result::Result<
        (
            crate::conversation::message::Message,
            crate::providers::base::ProviderUsage,
        ),
        crate::providers::errors::ProviderError,
    > {
        unreachable!("the turn-start check never calls the model")
    }
    fn get_model_config(&self) -> crate::model::ModelConfig {
        crate::model::ModelConfig::new_or_fail("keepalive-turn-model")
    }
}

/// The saved registry's copy of `WORKER`'s grant.
fn saved_grant(f: &Fixture) -> Value {
    let saved: Value = serde_json::from_slice(
        &fs::read(f.root.join("manager").join("connections.json")).expect("the registry is saved"),
    )
    .unwrap();
    saved["scopes"][WORKER].clone()
}

/// `WORKER`'s row in the grants list.
async fn listed_grant(manager: &CrewManager) -> Value {
    let listed = manager.session_grants(CONNECTION_ID).await.unwrap();
    listed["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["session_id"] == WORKER)
        .cloned()
        .expect("the grant is listed")
}

/// The requests any bridge received that carried the run's credential: the worker's own.
fn worker_frames(root: &Path) -> usize {
    frames(root)
        .iter()
        .filter(|frame| frame.get("credential").is_some())
        .count()
}

/// D-1: a policy change at the workspace (a channel's membership toggled) moves its epoch, and
/// the broker refuses the run as `grant_expired`. That used to reach the person as the broker's
/// raw envelope while the grant still read live. Now the refusal is the sentence a policy
/// change on this device gets, the grant stops here (and is saved stopped, as ended by the
/// workspace), the list says so, and nothing more is sent under it: no second worker request
/// and no revocation, because the workspace already refused the run.
#[tokio::test]
async fn a_run_its_own_task_ended_is_not_called_a_settings_change() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // W2-DMN-14: a finished task's terminal post ends its run at the workspace, and a request
    // just behind it (background compaction) meets `grant_expired`. That is the task ending,
    // not a policy change, and nothing is stamped on the grant, whose own stop is under way.
    let f = fixture("task-ended-post", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    f.manager
        .publish_run(WORKER, "progress note", "progress")
        .await
        .unwrap();
    assert!(!f
        .manager
        .ended_runs
        .lock()
        .unwrap()
        .contains("keepalive-run"));
    f.manager
        .publish_run(WORKER, "the result", "completed")
        .await
        .unwrap();
    assert!(f
        .manager
        .ended_runs
        .lock()
        .unwrap()
        .contains("keepalive-run"));
    drop(f);

    let f = fixture("task-ended", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    f.manager.note_run_ended("keepalive-run");
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let refused = f
        .manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "context.manifest", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        refused,
        "This task has ended, so its access to the workspace has ended too."
    );
    let kept = f.manager.registry.lock().await.scopes[WORKER].clone();
    assert_eq!(
        kept.revocation, None,
        "not stamped as ended by the workspace"
    );
}

/// W2-DMN-14: a person's Stop marks the grant before the workspace is asked, so a request
/// the workspace refuses meanwhile reads as the task ending too.
#[tokio::test]
async fn a_run_stopped_here_is_not_called_a_settings_change() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("stopped-here", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let scope = f.manager.registry.lock().await.scopes[WORKER].clone();
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .revocation = Some(Revocation::Unconfirmed);
    let refused = f
        .manager
        .heed_worker_refusal(
            WORKER,
            &scope,
            anyhow::anyhow!(
                "Crew broker refused request: {}",
                json!({"code": "grant_expired", "message": "grant_expired: run revoked, expired or policy changed"})
            ),
        )
        .await
        .to_string();
    assert_eq!(
        refused,
        "This task has ended, so its access to the workspace has ended too."
    );
    assert_eq!(
        f.manager.registry.lock().await.scopes[WORKER].revocation,
        Some(Revocation::Unconfirmed)
    );
}

#[tokio::test]
async fn a_run_the_workspace_ended_stops_here_with_the_policy_sentence() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("grant-expired", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let refused = f
        .manager
        .agent_request(WORKER, &cap, CONNECTION_ID, "context.manifest", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, GRANT_POLICY_CHANGED);
    assert!(!refused.contains('{') && !refused.contains("grant_expired"));
    assert_eq!(worker_frames(&f.root), 1);

    let stopped = f.manager.registry.lock().await.scopes[WORKER].clone();
    assert!(stopped.expired);
    assert_eq!(stopped.revocation, Some(Revocation::EndedByWorkspace));
    let saved = saved_grant(&f);
    assert_eq!(saved["expired"], true);
    assert_eq!(saved["revocation"], "ended_by_workspace");
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["expired"], true);
    assert_eq!(listed["revocation"], "ended_by_workspace");
    assert!(listed["remote_revocation_confirmed"].is_null());

    // Every later use is refused here, in the same words, without asking the workspace.
    for _ in 0..2 {
        assert_eq!(
            f.manager
                .agent_request(WORKER, &cap, CONNECTION_ID, "messages.history", json!({}))
                .await
                .unwrap_err()
                .to_string(),
            GRANT_POLICY_CHANGED
        );
        assert_eq!(
            f.manager
                .check_dispatch(WORKER, &cap)
                .await
                .unwrap_err()
                .to_string(),
            GRANT_POLICY_CHANGED
        );
    }
    assert_eq!(worker_frames(&f.root), 1);
    assert!(
        !requests(&f.root)
            .iter()
            .any(|(_, method)| method == "run.revoke"),
        "the workspace ended the run itself; nothing is revoked there"
    );
    // A person's revoke afterwards is still theirs to make, and reads as a revocation.
    f.manager.revoke_session(WORKER).await.unwrap();
    assert_eq!(
        f.manager
            .check_dispatch(WORKER, &cap)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_REVOKED
    );
}

/// D-1 at turn start: the check every model call makes on a scoped chat reads the workspace,
/// and the `grant_expired` answer is the policy sentence there too (the CLI's and the chat's
/// "Model request failed"), never `Crew broker refused request: {…}`.
#[tokio::test]
async fn a_turn_the_workspace_refuses_says_so_in_words() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("turn-grant-expired", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let provider = TurnProvider;
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .provider_binding = provider_binding(&provider);
    let refused = f
        .manager
        .check_provider_dispatch(WORKER, &provider)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, GRANT_POLICY_CHANGED);
    assert_eq!(listed_grant(&f.manager).await["expired"], true);
    // The next turn is refused before anything is sent.
    assert_eq!(
        f.manager
            .check_provider_dispatch(WORKER, &provider)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_POLICY_CHANGED
    );
    assert_eq!(worker_frames(&f.root), 1);
}

/// Any other refusal the workspace answers at turn start is a sentence too, and does not stop
/// the grant: only `grant_expired` means the workspace ended the run.
#[tokio::test]
async fn another_refusal_at_turn_start_is_a_sentence_and_leaves_the_grant_alone() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("turn-channel-gone", &["channel-gone"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let provider = TurnProvider;
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .provider_binding = provider_binding(&provider);
    let refused = f
        .manager
        .check_provider_dispatch(WORKER, &provider)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, "Crew refused the request: channel unavailable.");
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["expired"], false);
    assert!(listed["revocation"].is_null());
}

/// A run that simply ran out of time is refused as `grant_expired` too. It is not a policy
/// change and not a revocation: its own sentence, and the grant is left as it is, since its
/// `expires_at` already reads Expired everywhere.
#[tokio::test]
async fn a_run_that_ran_out_of_time_says_so_and_is_not_marked_revoked() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("grant-timed-out", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .expires_at = Some(1);
    let refused = f
        .manager
        .worker_request(WORKER, "context.manifest", json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, GRANT_TIMED_OUT);
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["expired"], false);
    assert!(listed["revocation"].is_null());
}

/// F3: a revoke while the workspace cannot be reached stops the grant here and says the
/// workspace has not confirmed; the grants list says so too. When a person connects again,
/// the daemon asks the workspace to revoke the run by itself, with no Retry: the list then
/// reads confirmed, and the run is revoked exactly once.
#[tokio::test]
async fn an_unconfirmed_revocation_is_confirmed_by_itself_on_reconnect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("revoke-reconnect", &["serve", "serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    let outcome = f.manager.revoke_session(WORKER).await.unwrap();
    assert!(!outcome.remote_confirmed);
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["expired"], true);
    assert_eq!(listed["revocation"], "unconfirmed");
    assert_eq!(listed["remote_revocation_confirmed"], false);
    assert_eq!(saved_grant(&f)["revocation"], "unconfirmed");
    // Refused here at once, whatever the workspace says.
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    assert_eq!(
        f.manager
            .check_dispatch(WORKER, &cap)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_REVOKED
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!requests(&f.root)
        .iter()
        .any(|(_, method)| method == "run.revoke"));

    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = f.manager.clone();
    until(async || listed_grant(&manager).await["remote_revocation_confirmed"] == true).await;
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["revocation"], "confirmed");
    assert_eq!(listed["expired"], true);
    assert_eq!(saved_grant(&f)["revocation"], "confirmed");
    let revokes: Vec<Value> = frames(&f.root)
        .into_iter()
        .filter(|frame| frame["method"] == "run.revoke")
        .collect();
    assert_eq!(revokes.len(), 1, "{revokes:?}");
    assert_eq!(revokes[0]["params"]["run_id"], "keepalive-run");
    assert_eq!(
        methods_on(&f.root, 2).last().map(String::as_str),
        Some("run.revoke")
    );

    // Confirmed is final: a later connect asks nothing again.
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        frames(&f.root)
            .iter()
            .filter(|frame| frame["method"] == "run.revoke")
            .count(),
        1
    );
}

/// F3 without anyone pressing anything: the revoke's own request loses its bridge, the
/// keepalive's re-dial brings the connection back, and that connect asks the workspace again.
#[tokio::test]
async fn a_keepalive_redial_confirms_an_unconfirmed_revocation() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        retry_delays: [Duration::from_millis(50); 3],
        ..quiet()
    };
    let f = fixture("revoke-redial", &["drop-after-1", "serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let outcome = f.manager.revoke_session(WORKER).await.unwrap();
    assert!(!outcome.remote_confirmed, "the bridge dropped mid-request");
    let manager = f.manager.clone();
    until(async || listed_grant(&manager).await["remote_revocation_confirmed"] == true).await;
    assert!(spawns(&f.root) >= 2);
    assert_eq!(
        methods_on(&f.root, spawns(&f.root))
            .last()
            .map(String::as_str),
        Some("run.revoke")
    );
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// A run the workspace answered and refused to revoke is not asked about again and again
/// while the connection stays up; it stays unconfirmed, is shown so, and is asked again at the
/// next reconnect.
#[tokio::test]
async fn a_revocation_the_workspace_refused_is_asked_again_only_at_reconnect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        revocation_retry_first: Duration::from_millis(20),
        revocation_retry_max: Duration::from_millis(40),
        ..quiet()
    };
    let f = fixture("revoke-refused", &["refuse-revoke", "serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let outcome = f.manager.revoke_session(WORKER).await.unwrap();
    assert!(!outcome.remote_confirmed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let revokes = |root: &Path| {
        requests(root)
            .iter()
            .filter(|(_, method)| method == "run.revoke")
            .count()
    };
    assert_eq!(revokes(&f.root), 1);
    assert_eq!(listed_grant(&f.manager).await["revocation"], "unconfirmed");

    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = f.manager.clone();
    until(async || listed_grant(&manager).await["revocation"] == "confirmed").await;
    assert_eq!(revokes(&f.root), 2);
}

/// F3 across a restart: the stop is saved as unconfirmed, and the next daemon to connect
/// asks the workspace again by itself.
#[tokio::test]
async fn an_unconfirmed_revocation_survives_a_restart_and_is_asked_again() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("revoke-restart", &["serve", "serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    assert!(
        !f.manager
            .revoke_session(WORKER)
            .await
            .unwrap()
            .remote_confirmed
    );
    assert_eq!(saved_grant(&f)["revocation"], "unconfirmed");

    let restarted = CrewManager::shared(f.root.join("manager")).unwrap();
    restarted.set_keepalive_timing(quiet());
    assert_eq!(listed_grant(&restarted).await["revocation"], "unconfirmed");
    restarted.connect(CONNECTION_ID).await.unwrap();
    let manager = restarted.clone();
    until(async || listed_grant(&manager).await["revocation"] == "confirmed").await;
    assert_eq!(saved_grant(&f)["revocation"], "confirmed");
    restarted.disconnect(CONNECTION_ID).await.unwrap();
}

/// The run of the grant [`grant_chat`] records.
const EARLIER_RUN: &str = "earlier-run";

/// A session store of the test's own for `f`'s manager, and a saved chat in it: the store, the
/// chat's id and its incarnation.
async fn saved_chat(f: &Fixture) -> (Arc<crate::session::SessionManager>, String, i64) {
    let data = f.root.join("sessions");
    let work = f.root.join("work");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&work).unwrap();
    let store = Arc::new(crate::session::SessionManager::new(data));
    f.manager.use_session_store(store.clone());
    let chat = new_chat(&store, &work).await;
    let incarnation = store.session_incarnation(&chat).await.unwrap().unwrap();
    (store, chat, incarnation)
}

async fn new_chat(store: &crate::session::SessionManager, work: &Path) -> String {
    store
        .create_session(
            work.to_path_buf(),
            "chat".into(),
            crate::session::session_manager::SessionType::User,
        )
        .await
        .unwrap()
        .id
}

/// A live grant of `chat` (bound to `incarnation`) on [`EARLIER_RUN`], made to
/// [`TurnProvider`] in the fixture's channel, so the chat can be granted again through
/// `begin_run`. Its run ends in 2100, so nothing forgets it as settled.
async fn grant_chat(f: &Fixture, chat: &str, incarnation: i64) {
    let epoch = f
        .manager
        .connection(CONNECTION_ID)
        .await
        .unwrap()
        .policy_epoch;
    f.manager.registry.lock().await.scopes.insert(
        chat.into(),
        Scope {
            connection_id: CONNECTION_ID.into(),
            run_id: EARLIER_RUN.into(),
            channel_id: "keepalive-channel".into(),
            source_channels: vec!["keepalive-channel".into()],
            epoch,
            provider_binding: provider_binding(&TurnProvider),
            public_provider: false,
            origin_restricted: false,
            institution_ids: BTreeSet::new(),
            institution_policy: true,
            expired: false,
            expires_at: Some(4_102_444_800),
            labels: None,
            session_incarnation: Some(incarnation),
            session_store: f.manager.own_store(),
            revocation: None,
        },
    );
    f.manager
        .write_credential(&format!("run:{chat}"), "earlier-credential")
        .unwrap();
}

/// How many times any bridge was asked to `run.revoke` `run_id`.
fn revokes_of(root: &Path, run_id: &str) -> usize {
    frames(root)
        .iter()
        .filter(|frame| frame["method"] == "run.revoke" && frame["params"]["run_id"] == run_id)
        .count()
}

/// The grants list's `key` rows for `chat`.
async fn rows_of(manager: &CrewManager, key: &str, chat: &str) -> Vec<Value> {
    let listed = manager.session_grants(CONNECTION_ID).await.unwrap();
    listed[key]
        .as_array()
        .unwrap_or_else(|| panic!("no {key} in {listed}"))
        .iter()
        .filter(|row| row["session_id"] == chat)
        .cloned()
        .collect()
}

/// The earlier grants the registry file keeps, as saved.
fn saved_replaced(f: &Fixture) -> Vec<Value> {
    let saved: Value = serde_json::from_slice(
        &fs::read(f.root.join("manager").join("connections.json")).expect("the registry is saved"),
    )
    .unwrap();
    saved["replaced"].as_array().cloned().unwrap_or_default()
}

/// F3, granting the same chat again. The person revoked during an outage, so the stop is
/// unconfirmed; the connection came back and the workspace refused the daemon's own retry, so
/// it would be asked again only at the next reconnect; then the person pressed Grant access
/// again. The new grant used to overwrite the only record of the earlier stop: nothing ever
/// sent `run.revoke` for that run again, it stayed live at the workspace until it lapsed, and
/// the grants list stopped showing it. Now the earlier grant is kept: asked about again at
/// once, listed and saved as replaced and unconfirmed, and confirmed at the next reconnect —
/// while the new grant is the chat's, live, and never revoked.
#[tokio::test]
async fn granting_a_chat_again_keeps_asking_to_revoke_its_unconfirmed_earlier_run() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "regrant-unconfirmed",
        &["serve", "refuse-revoke", "serve"],
        quiet(),
    )
    .await;
    allow_grants(&f.root);
    let (_store, chat, incarnation) = saved_chat(&f).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_chat(&f, &chat, incarnation).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    assert!(
        !f.manager
            .revoke_session(&chat)
            .await
            .unwrap()
            .remote_confirmed
    );

    // Back up; the daemon asks by itself, and the workspace refuses.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let root = f.root.clone();
    until(async || revokes_of(&root, EARLIER_RUN) == 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 1, "asked once per pass");
    assert_eq!(
        rows_of(&f.manager, "grants", &chat).await[0]["revocation"],
        "unconfirmed"
    );

    // The person grants the chat access again.
    let admission = f
        .manager
        .begin_run(
            &chat,
            CONNECTION_ID,
            "keepalive-channel",
            vec![],
            &TurnProvider,
        )
        .await
        .unwrap();
    assert_eq!(admission.run_id, REGRANTED_RUN);

    // The earlier run is asked about again at once (refused again on this bridge)...
    until(async || revokes_of(&root, EARLIER_RUN) == 2).await;
    // ...and is still listed and saved, apart from the chat's grant, which is the new one.
    let current = rows_of(&f.manager, "grants", &chat).await;
    assert_eq!(current.len(), 1, "{current:?}");
    assert_eq!(current[0]["run_id"], REGRANTED_RUN);
    assert_eq!(current[0]["expired"], false);
    assert!(current[0]["revocation"].is_null());
    let replaced = rows_of(&f.manager, "replaced_grants", &chat).await;
    assert_eq!(replaced.len(), 1, "{replaced:?}");
    assert_eq!(replaced[0]["run_id"], EARLIER_RUN);
    assert_eq!(replaced[0]["expired"], true);
    assert_eq!(replaced[0]["revocation"], "unconfirmed");
    assert_eq!(replaced[0]["remote_revocation_confirmed"], false);
    let saved = saved_replaced(&f);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["session_id"], chat.as_str());
    assert_eq!(saved[0]["scope"]["run_id"], EARLIER_RUN);
    assert_eq!(saved[0]["scope"]["revocation"], "unconfirmed");
    assert!(
        !f.manager
            .remote_revocation_confirmed(&chat, EARLIER_RUN)
            .await
    );

    // The next reconnect confirms it.
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = f.manager.clone();
    let id = chat.clone();
    until(async || manager.remote_revocation_confirmed(&id, EARLIER_RUN).await).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 3);
    assert_eq!(
        methods_on(&f.root, 3).last().map(String::as_str),
        Some("run.revoke")
    );
    let replaced = rows_of(&f.manager, "replaced_grants", &chat).await;
    assert_eq!(replaced[0]["revocation"], "confirmed");
    assert_eq!(replaced[0]["remote_revocation_confirmed"], true);
    assert_eq!(saved_replaced(&f)[0]["scope"]["revocation"], "confirmed");
    // The new grant was never asked about, and is still the chat's, live.
    assert_eq!(revokes_of(&f.root, REGRANTED_RUN), 0);
    let current = rows_of(&f.manager, "grants", &chat).await;
    assert_eq!(current[0]["run_id"], REGRANTED_RUN);
    assert_eq!(current[0]["expired"], false);

    // Confirmed is final: a later connect asks nothing again.
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 3);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// F3, a deleted chat's id handed to a new chat — a task whose setup failed, whose chat was
/// deleted, retried at once. The grant made to the deleted chat is pruned the first time the
/// id is looked up (SCOPE-BIND), and a stop of it the workspace had not confirmed used to go
/// with it. Now that stop is kept, listed apart from any chat's grant, and confirmed when the
/// connection comes back, while the new chat under the id holds no grant at all.
#[tokio::test]
async fn a_reissued_chat_id_keeps_the_unconfirmed_revocation_of_the_deleted_chats_grant() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("reissue-unconfirmed", &["serve", "serve"], quiet()).await;
    let (store, chat, incarnation) = saved_chat(&f).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_chat(&f, &chat, incarnation).await;
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    assert!(
        !f.manager
            .revoke_session(&chat)
            .await
            .unwrap()
            .remote_confirmed
    );

    store.delete_session(&chat).await.unwrap();
    store.forget_minted_session_ids_for_test().await.unwrap();
    let reissued = new_chat(&store, &f.root.join("work")).await;
    assert_eq!(
        reissued, chat,
        "the fixture must hand the deleted chat's id to the next chat, or it proves nothing"
    );

    assert!(rows_of(&f.manager, "grants", &chat).await.is_empty());
    assert!(!f.manager.is_scoped_session(&chat).await);
    let replaced = rows_of(&f.manager, "replaced_grants", &chat).await;
    assert_eq!(replaced.len(), 1, "{replaced:?}");
    assert_eq!(replaced[0]["run_id"], EARLIER_RUN);
    assert_eq!(replaced[0]["revocation"], "unconfirmed");
    assert_eq!(saved_replaced(&f).len(), 1);
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 0, "nothing was connected");

    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = f.manager.clone();
    let id = chat.clone();
    until(async || manager.remote_revocation_confirmed(&id, EARLIER_RUN).await).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 1);
    assert_eq!(
        rows_of(&f.manager, "replaced_grants", &chat).await[0]["revocation"],
        "confirmed"
    );
    assert!(rows_of(&f.manager, "grants", &chat).await.is_empty());
    assert!(!f.manager.is_scoped_session(&chat).await);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// Only an unconfirmed stop is kept when its chat's id stops holding it; a live grant, a
/// confirmed stop and one the workspace ended itself go as they always did. Removing the
/// connection forgets what it kept, since nothing can ask its workspace any more.
#[test]
fn only_an_unconfirmed_stop_is_kept_when_replaced() {
    let scope = |run: &str, expired: bool, revocation: Option<Revocation>| Scope {
        connection_id: CONNECTION_ID.into(),
        run_id: run.into(),
        channel_id: "keepalive-channel".into(),
        source_channels: vec![],
        epoch: 1,
        provider_binding: "keepalive-provider".into(),
        public_provider: false,
        origin_restricted: false,
        institution_ids: BTreeSet::new(),
        institution_policy: true,
        expired,
        expires_at: Some(4_102_444_800),
        labels: None,
        session_incarnation: None,
        session_store: None,
        revocation,
    };
    let mut registry = Registry::default();
    for (run, expired, revocation, kept) in [
        ("live", false, None, false),
        ("confirmed", true, Some(Revocation::Confirmed), false),
        ("ended", true, Some(Revocation::EndedByWorkspace), false),
        ("unknown", true, None, false),
        ("unconfirmed", true, Some(Revocation::Unconfirmed), true),
    ] {
        assert_eq!(
            registry.keep_replaced(WORKER, scope(run, expired, revocation)),
            kept,
            "{run}"
        );
    }
    // Kept once, however often it is handed over.
    assert!(registry.keep_replaced(
        WORKER,
        scope("unconfirmed", true, Some(Revocation::Unconfirmed))
    ));
    assert_eq!(registry.replaced.len(), 1);
    assert_eq!(registry.replaced[0].scope.run_id, "unconfirmed");
    // A grant the id still holds is not an earlier one.
    registry.scopes.insert(
        WORKER.into(),
        scope("held", true, Some(Revocation::Unconfirmed)),
    );
    assert!(!registry.keep_replaced(WORKER, scope("held", true, Some(Revocation::Unconfirmed))));
    assert_eq!(registry.replaced.len(), 1);
}

/// An earlier grant is forgotten once settled: a week past its run's own end, confirmed or
/// not, since the workspace honors the run no longer; and at once when confirmed with no end
/// recorded. An unconfirmed one with no end recorded is kept until the workspace confirms it.
#[test]
fn an_earlier_grant_is_forgotten_only_once_settled() {
    const WEEK: u64 = 7 * 24 * 60 * 60;
    let now = 1_800_000_000;
    let kept = |run: &str, end: Option<u64>, revocation: Revocation| ReplacedGrant {
        session_id: WORKER.into(),
        scope: Scope {
            connection_id: CONNECTION_ID.into(),
            run_id: run.into(),
            channel_id: "keepalive-channel".into(),
            source_channels: vec![],
            epoch: 1,
            provider_binding: "keepalive-provider".into(),
            public_provider: false,
            origin_restricted: false,
            institution_ids: BTreeSet::new(),
            institution_policy: true,
            expired: true,
            expires_at: end,
            labels: None,
            session_incarnation: None,
            session_store: None,
            revocation: Some(revocation),
        },
    };
    let mut registry = Registry {
        replaced: vec![
            kept("ended-now", Some(now), Revocation::Confirmed),
            kept(
                "unconfirmed-within-week",
                Some(now - WEEK + 1),
                Revocation::Unconfirmed,
            ),
            kept(
                "unconfirmed-week-past",
                Some(now - WEEK),
                Revocation::Unconfirmed,
            ),
            kept(
                "confirmed-week-past",
                Some(now - WEEK),
                Revocation::Confirmed,
            ),
            kept("unconfirmed-no-end", None, Revocation::Unconfirmed),
            kept("confirmed-no-end", None, Revocation::Confirmed),
        ],
        ..Registry::default()
    };
    registry.forget_settled_replaced(now);
    let left: Vec<&str> = registry
        .replaced
        .iter()
        .map(|kept| kept.scope.run_id.as_str())
        .collect();
    assert_eq!(
        left,
        ["ended-now", "unconfirmed-within-week", "unconfirmed-no-end"]
    );
}

/// When two processes' registries meet (D8), an earlier grant kept for its revocation is
/// never lost and what the workspace said about it is never forgotten: one this process kept
/// and the file never heard of is carried in while its connection is saved; the more a side
/// knows (confirmed over unconfirmed) wins either way round, including against this process's
/// record of the same run as a chat's grant; and a run the file holds as a chat's grant, a
/// confirmed one the file has forgotten, or one of a removed connection is not carried.
#[test]
fn an_earlier_grant_survives_a_registry_merge() {
    let scope = |run: &str, revocation: Revocation| Scope {
        connection_id: CONNECTION_ID.into(),
        run_id: run.into(),
        channel_id: "keepalive-channel".into(),
        source_channels: vec![],
        epoch: 1,
        provider_binding: "keepalive-provider".into(),
        public_provider: false,
        origin_restricted: false,
        institution_ids: BTreeSet::new(),
        institution_policy: true,
        expired: true,
        expires_at: Some(4_102_444_800),
        labels: None,
        session_incarnation: None,
        session_store: None,
        revocation: Some(revocation),
    };
    let kept = |run: &str, revocation: Revocation| ReplacedGrant {
        session_id: WORKER.into(),
        scope: scope(run, revocation),
    };
    let saved = |replaced: Vec<ReplacedGrant>| Registry {
        connections: vec![connection()],
        replaced,
        ..Registry::default()
    };

    // Kept here, never saved: carried in.
    let here = saved(vec![kept("mine", Revocation::Unconfirmed)]);
    let mut file = saved(vec![]);
    carry_process_state(&here, &mut file);
    assert_eq!(file.replaced.len(), 1);
    assert_eq!(file.replaced[0].scope.run_id, "mine");

    // Confirmed on either side stays confirmed.
    for (mine, theirs) in [
        (Revocation::Confirmed, Revocation::Unconfirmed),
        (Revocation::Unconfirmed, Revocation::Confirmed),
    ] {
        let mut file = saved(vec![kept("both", theirs)]);
        carry_process_state(&saved(vec![kept("both", mine)]), &mut file);
        assert_eq!(file.replaced.len(), 1);
        assert_eq!(
            file.replaced[0].scope.revocation,
            Some(Revocation::Confirmed),
            "{mine:?} over {theirs:?}"
        );
    }
    // This process heard the confirmation while the run was still the chat's grant; the file
    // has since kept it as an earlier grant.
    let mut here = saved(vec![]);
    here.scopes
        .insert(WORKER.into(), scope("moved", Revocation::Confirmed));
    let mut file = saved(vec![kept("moved", Revocation::Unconfirmed)]);
    carry_process_state(&here, &mut file);
    assert_eq!(
        file.replaced[0].scope.revocation,
        Some(Revocation::Confirmed)
    );
    // And the other way: kept here and confirmed, still the chat's grant in the file.
    let here = saved(vec![kept("moved", Revocation::Confirmed)]);
    let mut file = saved(vec![]);
    file.scopes
        .insert(WORKER.into(), scope("moved", Revocation::Unconfirmed));
    carry_process_state(&here, &mut file);
    assert!(file.replaced.is_empty(), "the file's grant speaks for it");
    assert_eq!(file.scopes[WORKER].revocation, Some(Revocation::Confirmed));

    // Not carried: a run the file holds as a chat's grant, a confirmed one the file forgot,
    // and one whose connection was removed.
    let mut file = saved(vec![]);
    file.scopes
        .insert(WORKER.into(), scope("held", Revocation::Unconfirmed));
    carry_process_state(
        &saved(vec![kept("held", Revocation::Unconfirmed)]),
        &mut file,
    );
    assert!(file.replaced.is_empty());
    let mut file = saved(vec![]);
    carry_process_state(&saved(vec![kept("done", Revocation::Confirmed)]), &mut file);
    assert!(file.replaced.is_empty());
    let mut file = Registry::default();
    carry_process_state(
        &saved(vec![kept("removed", Revocation::Unconfirmed)]),
        &mut file,
    );
    assert!(file.replaced.is_empty());
}

/// A confirmation heard by one process is never replaced by another's "not yet" when their
/// registries meet (D8), whichever way round.
#[test]
fn a_confirmed_revocation_is_never_forgotten_across_processes() {
    let registry = |revocation: Option<Revocation>| {
        let mut scope = Scope {
            connection_id: CONNECTION_ID.into(),
            run_id: "keepalive-run".into(),
            channel_id: "keepalive-channel".into(),
            source_channels: vec![],
            epoch: 1,
            provider_binding: "keepalive-provider".into(),
            public_provider: false,
            origin_restricted: false,
            institution_ids: BTreeSet::new(),
            institution_policy: true,
            expired: true,
            expires_at: None,
            labels: None,
            session_incarnation: None,
            session_store: None,
            revocation: None,
        };
        scope.revocation = revocation;
        Registry {
            connections: vec![],
            scopes: HashMap::from([(WORKER.to_owned(), scope)]),
            replaced: Vec::new(),
            pending_device: None,
            completed_preparations: HashMap::new(),
            ..Default::default()
        }
    };
    for (here, theirs, merged) in [
        (
            Some(Revocation::Confirmed),
            Some(Revocation::Unconfirmed),
            Some(Revocation::Confirmed),
        ),
        (
            Some(Revocation::Unconfirmed),
            Some(Revocation::Confirmed),
            Some(Revocation::Confirmed),
        ),
        (
            Some(Revocation::Unconfirmed),
            None,
            Some(Revocation::Unconfirmed),
        ),
        (
            None,
            Some(Revocation::EndedByWorkspace),
            Some(Revocation::EndedByWorkspace),
        ),
        (
            Some(Revocation::EndedByWorkspace),
            Some(Revocation::Unconfirmed),
            Some(Revocation::EndedByWorkspace),
        ),
    ] {
        let mut file = registry(theirs);
        carry_process_state(&registry(here), &mut file);
        assert_eq!(
            file.scopes[WORKER].revocation, merged,
            "{here:?} over {theirs:?}"
        );
    }
}

/// P-1: saving a connection exactly as it is (`privacy set-personal` with the mode it already
/// has) is not a save: the policy epoch stays, the bridge stays up, and every grant keeps
/// working. A save that does change something still ends the grants, as it must.
#[tokio::test]
async fn saving_a_connection_unchanged_changes_nothing() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("unchanged-save", &["serve", "serve"], quiet()).await;
    // A save checks the server group's ID, which the other tests never need.
    f.manager.registry.lock().await.connections[0].cluster_connection_id =
        "5a5a5a5a-5a5a-45a5-85a5-5a5a5a5a5a5a".into();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let before = f.manager.connection(CONNECTION_ID).await.unwrap();
    let bridge = f.manager.transport(CONNECTION_ID).await.unwrap();
    let same = |c: &Connection, mode: ClusterMode| SaveConnection {
        preparation_id: None,
        name: c.name.clone(),
        ssh_target: c.ssh_target.clone(),
        port: c.port,
        identity_file: c.identity_file.clone(),
        proxy_jump: c.proxy_jump.clone(),
        socket_path: c.socket_path.clone(),
        owner_uid: c.owner_uid,
        workspace_id: c.workspace_id.clone(),
        workspace_public_key: c.workspace_public_key.clone(),
        remote_root: c.remote_root.clone(),
        remote_execution: c.remote_execution,
        remote_access: Default::default(),
        cluster_connection_id: Some(c.cluster_connection_id.clone()),
        mode,
        institution_id: c.institution_id.clone(),
    };
    for cluster in [true, false] {
        let mut input = same(&before, before.mode);
        if !cluster {
            input.cluster_connection_id = None;
        }
        let answered = f.manager.update(CONNECTION_ID, input).await.unwrap();
        assert_eq!(answered.policy_epoch, before.policy_epoch);
        assert_eq!(answered.status, "connected");
    }
    let after = f.manager.connection(CONNECTION_ID).await.unwrap();
    assert_eq!(after.policy_epoch, before.policy_epoch);
    assert_eq!(after.status, "connected");
    assert!(Arc::ptr_eq(
        &bridge,
        &f.manager.transport(CONNECTION_ID).await.unwrap()
    ));
    assert_eq!(spawns(&f.root), 1, "the bridge was never dropped");
    let listed = listed_grant(&f.manager).await;
    assert_eq!(listed["expired"], false);
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    f.manager.check_dispatch(WORKER, &cap).await.unwrap();

    // A refused edit changes nothing either, the bridge included: whether the input itself is
    // refused, or the save refuses it against what is saved — an institution that does not
    // normalize, or a private connection with no institution. Those two used to drop the
    // bridge first and refuse after.
    let mut refused = same(&before, before.mode);
    refused.ssh_target = "bad target;".into();
    assert!(f.manager.update(CONNECTION_ID, refused).await.is_err());
    let mut unnormalized = same(&before, before.mode);
    unnormalized.institution_id = Some("not an institution!".into());
    assert!(f
        .manager
        .update(CONNECTION_ID, unnormalized)
        .await
        .unwrap_err()
        .to_string()
        .contains("canonical institution ID"));
    assert_eq!(
        f.manager
            .update(CONNECTION_ID, same(&before, ClusterMode::Private))
            .await
            .unwrap_err()
            .to_string(),
        "Choose this private SSH connection's institution before saving"
    );
    let after = f.manager.connection(CONNECTION_ID).await.unwrap();
    assert_eq!(after.status, "connected");
    assert_eq!(after.policy_epoch, before.policy_epoch);
    assert_eq!(after.mode, before.mode);
    assert!(Arc::ptr_eq(
        &bridge,
        &f.manager.transport(CONNECTION_ID).await.unwrap()
    ));
    assert_eq!(spawns(&f.root), 1, "a refused edit dropped the bridge");
    f.manager.check_dispatch(WORKER, &cap).await.unwrap();

    // Another process renamed it since this one loaded (D8): saving the name this process
    // still holds is a change to the saved connection, not a no-op, and is saved as one.
    let path = f.root.join("manager").join("connections.json");
    let mut on_disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    on_disk["connections"][0]["name"] = json!("renamed elsewhere");
    fs::write(&path, serde_json::to_vec(&on_disk).unwrap()).unwrap();
    let resaved = f
        .manager
        .update(CONNECTION_ID, same(&before, before.mode))
        .await
        .unwrap();
    assert_eq!(resaved.name, before.name);
    assert!(resaved.policy_epoch > before.policy_epoch);

    // A real change is a save: the epoch moves, the bridge is replaced, and the grant ends.
    // The route is the same, so the save reconnects it over a new, verified bridge
    // (W2-DMN-8); that does not revive the grant.
    let mut renamed = same(&before, before.mode);
    renamed.name = "renamed fixture".into();
    let saved = f.manager.update(CONNECTION_ID, renamed).await.unwrap();
    assert!(saved.policy_epoch > before.policy_epoch);
    assert_eq!(saved.status, "connected");
    assert!(!Arc::ptr_eq(
        &bridge,
        &f.manager.transport(CONNECTION_ID).await.unwrap()
    ));
    assert_eq!(
        f.manager
            .check_dispatch(WORKER, &cap)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_POLICY_CHANGED
    );
}

/// W2-DMN-8: a person's own privacy save on a connected connection reconnects it, verified
/// again, with the new mode; a save that changes where the bridge goes does not; and a
/// reconnect that fails leaves it offline, saying why.
#[tokio::test]
async fn a_privacy_save_reconnects_a_connected_connection() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("privacy-save", &["serve", "serve", "unreachable"], quiet()).await;
    f.manager.registry.lock().await.connections[0].cluster_connection_id =
        "6b6b6b6b-6b6b-46b6-86b6-6b6b6b6b6b6b".into();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let before = f.manager.connection(CONNECTION_ID).await.unwrap();
    let edit = |c: &Connection, mode: ClusterMode, institution: Option<&str>| SaveConnection {
        preparation_id: None,
        name: c.name.clone(),
        ssh_target: c.ssh_target.clone(),
        port: c.port,
        identity_file: c.identity_file.clone(),
        proxy_jump: c.proxy_jump.clone(),
        socket_path: c.socket_path.clone(),
        owner_uid: c.owner_uid,
        workspace_id: c.workspace_id.clone(),
        workspace_public_key: c.workspace_public_key.clone(),
        remote_root: c.remote_root.clone(),
        remote_execution: c.remote_execution,
        remote_access: Default::default(),
        cluster_connection_id: Some(c.cluster_connection_id.clone()),
        mode,
        institution_id: institution.map(str::to_owned),
    };
    let other = match before.mode {
        ClusterMode::Public => ClusterMode::Private,
        ClusterMode::Private => ClusterMode::Public,
    };
    let saved = f
        .manager
        .update(CONNECTION_ID, edit(&before, other, Some("ucsf")))
        .await
        .unwrap();
    assert_eq!(saved.mode, other);
    assert_eq!(saved.status, "connected");
    assert!(saved.policy_epoch > before.policy_epoch);
    assert_eq!(spawns(&f.root), 2, "one new bridge");
    assert_eq!(methods_on(&f.root, 2), ["hello"], "verified from scratch");

    // A reconnect that fails leaves it offline with the reason.
    let saved = f
        .manager
        .update(CONNECTION_ID, edit(&saved, before.mode, Some("ucsf")))
        .await
        .unwrap();
    assert_eq!(saved.mode, before.mode);
    assert_eq!(saved.status, "disconnected");
    assert!(saved.last_error.is_some());
    assert_eq!(spawns(&f.root), 3);

    // Disconnected, a save connects nothing.
    let saved = f
        .manager
        .update(CONNECTION_ID, edit(&saved, other, Some("ucsf")))
        .await
        .unwrap();
    assert_eq!(saved.status, "disconnected");
    assert_eq!(spawns(&f.root), 3);
}

/// How many `context.manifest` requests any bridge received: the live admissions.
fn manifests(root: &Path) -> usize {
    requests(root)
        .iter()
        .filter(|(_, method)| method == "context.manifest")
        .count()
}

/// CROSSCUT-7 and PROVIDERS-3: the workspace admits a scoped chat's provider once per model
/// request. Every other use of the provider (the reply loop read it once per streamed chunk,
/// and again to name the model, count tokens or title the chat) used to send its own
/// `context.manifest` over SSH, hundreds for one answer. Now those reuse the last admission of
/// the same grant, while a model request always asks afresh, and a grant stopped here is
/// refused at once whatever was admitted before.
#[tokio::test]
async fn provider_uses_share_one_live_admission_and_each_model_request_asks_afresh() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("provider-use", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let provider = TurnProvider;
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .provider_binding = provider_binding(&provider);

    for _ in 0..40 {
        f.manager
            .check_provider_use(WORKER, &provider)
            .await
            .unwrap();
    }
    assert_eq!(manifests(&f.root), 1, "forty uses, one admission");

    // A model request asks the workspace afresh, and later uses share that answer.
    f.manager
        .check_provider_dispatch(WORKER, &provider)
        .await
        .unwrap();
    assert_eq!(manifests(&f.root), 2);
    f.manager
        .check_provider_use(WORKER, &provider)
        .await
        .unwrap();
    assert_eq!(manifests(&f.root), 2);

    // An admission of one grant never stands for another: the chat granted again (a new run)
    // is admitted afresh.
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .run_id = "keepalive-run-again".into();
    f.manager
        .check_provider_use(WORKER, &provider)
        .await
        .unwrap();
    assert_eq!(manifests(&f.root), 3);

    // A stop here is refused at once, with nothing asked of the workspace.
    f.manager.revoke_session(WORKER).await.unwrap();
    assert_eq!(
        f.manager
            .check_provider_use(WORKER, &provider)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_REVOKED
    );
    assert_eq!(manifests(&f.root), 3);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// A live admission the workspace refused is never reused: the next use asks again, and the
/// refusal the workspace answered ends the grant here.
#[tokio::test]
async fn a_refused_admission_is_never_reused() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("provider-use-refused", &["grant-expired"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    let provider = TurnProvider;
    f.manager
        .registry
        .lock()
        .await
        .scopes
        .get_mut(WORKER)
        .unwrap()
        .provider_binding = provider_binding(&provider);
    assert_eq!(
        f.manager
            .check_provider_use(WORKER, &provider)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_POLICY_CHANGED
    );
    assert_eq!(
        f.manager
            .check_provider_use(WORKER, &provider)
            .await
            .unwrap_err()
            .to_string(),
        GRANT_POLICY_CHANGED
    );
    assert_eq!(manifests(&f.root), 1, "the stop is refused here, unasked");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// DAEMON-1: granting a chat again while its earlier grant is still live (another context
/// channel added, or Grant access again after a settings change) used to drop that grant with
/// no `run.revoke`: the workspace honored its run until it lapsed, and it was listed nowhere,
/// so nothing on this device could revoke it. Now the earlier grant is stopped by the new one,
/// listed as replaced, and revoked at the workspace by the daemon itself, while the new grant
/// is the chat's, live and never revoked.
#[tokio::test]
async fn granting_a_chat_again_revokes_its_still_live_earlier_run() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("regrant-live", &["serve"], quiet()).await;
    allow_grants(&f.root);
    let (_store, chat, incarnation) = saved_chat(&f).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_chat(&f, &chat, incarnation).await;
    assert_eq!(
        rows_of(&f.manager, "grants", &chat).await[0]["expired"],
        false
    );

    let admission = f
        .manager
        .begin_run(
            &chat,
            CONNECTION_ID,
            "keepalive-channel",
            vec![],
            &TurnProvider,
        )
        .await
        .unwrap();
    assert_eq!(admission.run_id, REGRANTED_RUN);

    let manager = f.manager.clone();
    let id = chat.clone();
    until(async || manager.remote_revocation_confirmed(&id, EARLIER_RUN).await).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 1);
    assert_eq!(revokes_of(&f.root, REGRANTED_RUN), 0);
    let replaced = rows_of(&f.manager, "replaced_grants", &chat).await;
    assert_eq!(replaced.len(), 1, "{replaced:?}");
    assert_eq!(replaced[0]["run_id"], EARLIER_RUN);
    assert_eq!(replaced[0]["expired"], true);
    assert_eq!(replaced[0]["revocation"], "confirmed");
    let current = rows_of(&f.manager, "grants", &chat).await;
    assert_eq!(current.len(), 1, "{current:?}");
    assert_eq!(current[0]["run_id"], REGRANTED_RUN);
    assert_eq!(current[0]["expired"], false);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// DAEMON-1, the other door: a still-live grant made to an earlier chat under a reissued id
/// is pruned when the id is next looked up (SCOPE-BIND). It used to go with no `run.revoke`;
/// now it is stopped, listed as replaced, and revoked when the connection is up.
#[tokio::test]
async fn a_reissued_chat_id_revokes_the_deleted_chats_still_live_grant() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("reissue-live", &["serve"], quiet()).await;
    let (store, chat, incarnation) = saved_chat(&f).await;
    grant_chat(&f, &chat, incarnation).await;
    store.delete_session(&chat).await.unwrap();
    store.forget_minted_session_ids_for_test().await.unwrap();
    let reissued = new_chat(&store, &f.root.join("work")).await;
    assert_eq!(
        reissued, chat,
        "the fixture must hand the deleted chat's id to the next chat, or it proves nothing"
    );

    assert!(!f.manager.is_scoped_session(&chat).await);
    let replaced = rows_of(&f.manager, "replaced_grants", &chat).await;
    assert_eq!(replaced.len(), 1, "{replaced:?}");
    assert_eq!(replaced[0]["run_id"], EARLIER_RUN);
    assert_eq!(replaced[0]["expired"], true);
    assert_eq!(replaced[0]["revocation"], "unconfirmed");

    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = f.manager.clone();
    let id = chat.clone();
    until(async || manager.remote_revocation_confirmed(&id, EARLIER_RUN).await).await;
    assert_eq!(revokes_of(&f.root, EARLIER_RUN), 1);
    assert!(!f.manager.is_scoped_session(&chat).await);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// What a grant becomes when its id stops holding it: stopped, and unconfirmed unless the
/// workspace already confirmed the revocation or ended the run itself.
#[test]
fn a_grant_stopped_by_another_door_is_a_stop_the_workspace_is_asked_about() {
    let scope = |expired: bool, revocation: Option<Revocation>| Scope {
        connection_id: CONNECTION_ID.into(),
        run_id: "superseded".into(),
        channel_id: "keepalive-channel".into(),
        source_channels: vec![],
        epoch: 1,
        provider_binding: "keepalive-provider".into(),
        public_provider: false,
        origin_restricted: false,
        institution_ids: BTreeSet::new(),
        institution_policy: true,
        expired,
        expires_at: Some(4_102_444_800),
        labels: None,
        session_incarnation: None,
        session_store: None,
        revocation,
    };
    for (expired, before, after) in [
        (false, None, Revocation::Unconfirmed),
        (true, None, Revocation::Unconfirmed),
        (true, Some(Revocation::Unconfirmed), Revocation::Unconfirmed),
        (true, Some(Revocation::Confirmed), Revocation::Confirmed),
        (
            true,
            Some(Revocation::EndedByWorkspace),
            Revocation::EndedByWorkspace,
        ),
    ] {
        let stopped = scope(expired, before).into_stopped();
        assert!(stopped.expired, "{before:?}");
        assert_eq!(stopped.revocation, Some(after), "{before:?}");
    }
    // A live grant stopped so is kept for its revocation when its id no longer holds it.
    let mut registry = Registry::default();
    assert!(registry.keep_replaced(WORKER, scope(false, None).into_stopped()));
}

/// DAEMON-7: removing a connection revokes its grants' runs at the workspace while this device
/// can still sign for them, and deletes their run credentials. Removal used to mark them
/// expired here and delete the device key without asking the workspace anything: every live run
/// stayed honored until it lapsed, its credential stayed on disk, and nothing on this device
/// could revoke it or list it.
#[tokio::test]
async fn removing_a_connection_revokes_its_live_runs_and_deletes_their_credentials() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("remove-live", &["serve"], quiet()).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    grant_worker(&f).await;
    assert!(f.manager.read_credential(&format!("run:{WORKER}")).is_ok());

    f.manager.remove(CONNECTION_ID).await.unwrap();

    assert_eq!(
        revokes_of(&f.root, "keepalive-run"),
        1,
        "the live run was revoked"
    );
    let scope = f.manager.registry.lock().await.scopes[WORKER].clone();
    assert!(scope.expired);
    assert_eq!(scope.revocation, Some(Revocation::Confirmed));
    assert!(
        f.manager.read_credential(&format!("run:{WORKER}")).is_err(),
        "the run credential went with the connection"
    );
    assert!(f
        .manager
        .read_credential(&format!("device:{CONNECTION_ID}"))
        .is_err());
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    assert!(f.manager.check_dispatch(WORKER, &cap).await.is_err());
}

/// A connection that is down when it is removed is not dialled: its grants stop here, their
/// credentials go, and what the workspace was never told is recorded as unconfirmed.
#[tokio::test]
async fn removing_a_disconnected_connection_stops_its_grants_without_dialling() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("remove-offline", &["serve"], quiet()).await;
    grant_worker(&f).await;

    f.manager.remove(CONNECTION_ID).await.unwrap();

    assert_eq!(spawns(&f.root), 0, "removal never dials");
    let scope = f.manager.registry.lock().await.scopes[WORKER].clone();
    assert!(scope.expired);
    assert_eq!(scope.revocation, Some(Revocation::Unconfirmed));
    // AO-11: the run lapses within the hour, so the grant can settle and be swept once its
    // chat is gone; it is kept while the chat exists.
    assert!(
        scope
            .expires_at
            .is_some_and(|end| end <= super::revocation::unix_now() + 60 * 60),
        "{:?}",
        scope.expires_at
    );
    assert!(f.manager.read_credential(&format!("run:{WORKER}")).is_err());
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    assert!(f.manager.check_dispatch(WORKER, &cap).await.is_err());
}

/// What every request on a connection whose workspace its host deleted is answered with: the
/// typed refusal and its sentence, naming the connection (its `hello` was v1 only, so it has no
/// signed name).
const DELETED: &str = "The host deleted keepalive fixture. Remove it from this computer.";

/// That `error` is the typed `crew_workspace_deleted` refusal.
fn assert_deleted_refusal(error: &anyhow::Error) {
    assert_eq!(
        super::CrewRefusal::find(error).map(super::CrewRefusal::code),
        Some("crew_workspace_deleted"),
        "{error:#}"
    );
    assert_eq!(error.to_string(), DELETED);
}

/// L7: a member connected but idle while the host deleted the workspace. Their daemon sent
/// nothing in the 30 s grace period, so it heard no `workspace_deleted`; the bridge ended when
/// the server stopped, and the dial after it met only the tombstone the server left. The
/// connection is marked deleted and says so in a code, nothing dials it again (the keepalive's
/// retries, a request or a person's Connect), and every request is answered
/// `crew_workspace_deleted`. It used to say it was reconnecting, for an hour.
#[tokio::test]
async fn a_bridge_that_finds_its_workspace_deleted_is_never_dialled_again() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "workspace-deleted-redial",
        &["end-after-1", "workspace-deleted", "serve"],
        fast(Duration::from_millis(50)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || status(&manager).await == ("disconnected".to_owned(), Some(DELETED.to_owned())))
        .await;
    assert!(f.manager.workspace_deleted(CONNECTION_ID));
    assert_eq!(error_code(&f.manager).await, Some("crew_workspace_deleted"));
    until(async || !owed(&manager)).await;
    assert_eq!(spawns(&f.root), 2);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 2, "never dialled again by itself");

    let refused = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    assert_deleted_refusal(&refused);
    let refused = f.manager.connect(CONNECTION_ID).await.unwrap_err();
    assert_deleted_refusal(&refused);
    assert_eq!(spawns(&f.root), 2, "nor by a request or a person's Connect");
    assert!(!owed(&f.manager));
}

/// L7: a member who was offline while the host deleted the workspace learns it at their next
/// Connect, from the tombstone, and nothing dials it again.
#[tokio::test]
async fn an_offline_member_learns_the_workspace_was_deleted_at_the_next_connect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "workspace-deleted-offline",
        &["workspace-deleted", "serve"],
        request_finds(Duration::from_millis(50)),
    )
    .await;
    let refused = f.manager.connect(CONNECTION_ID).await.unwrap_err();
    assert_deleted_refusal(&refused);
    assert!(
        refused
            .chain()
            .all(|cause| cause.downcast_ref::<SshFailure>().is_none()),
        "the refusal replaces the SSH failure, so the connect route answers it as every other \
         door does: {refused:?}"
    );
    assert!(f.manager.workspace_deleted(CONNECTION_ID));
    assert!(!owed(&f.manager), "nothing to retry");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1);
    let refused = f
        .manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap_err();
    assert_deleted_refusal(&refused);
    assert_eq!(spawns(&f.root), 1);
}

/// L7: a request whose bridge exited because the workspace's server stopped with the workspace
/// deleted is answered `crew_workspace_deleted`, on top of however its loss was typed, and
/// marks the connection deleted. A request lost to a server that merely stopped keeps its own
/// type and marks nothing.
#[tokio::test]
async fn a_request_lost_to_a_deleted_workspace_is_answered_deleted() {
    let root = tempfile::tempdir().unwrap();
    let manager = CrewManager::new(root.path().to_owned()).unwrap();
    let lost = |kind| {
        super::lost_request(
            anyhow::Error::new(SshFailure {
                kind,
                code: "ssh_eof".into(),
                status: "exit_1".into(),
                description: "SSH connection closed".into(),
                detail: None,
                host: None,
                outcome_unknown: true,
            }),
            super::Lost::WhileCarrying,
            "message.post",
            Some("post-key".into()),
            "lab",
        )
    };
    let error = manager
        .heed_workspace_deleted(
            "deleted-connection",
            Err(lost(SshFailureKind::WorkspaceDeleted)),
        )
        .await
        .unwrap_err();
    assert_eq!(
        super::CrewRefusal::find(&error).map(super::CrewRefusal::code),
        Some("crew_workspace_deleted"),
        "{error:#}"
    );
    assert_eq!(
        error.to_string(),
        "The host deleted this workspace. Remove it from this computer."
    );
    assert!(manager.workspace_deleted("deleted-connection"));

    let error = manager
        .heed_workspace_deleted(
            "stopped-connection",
            Err(lost(SshFailureKind::BrokerNotRunning)),
        )
        .await
        .unwrap_err();
    assert_eq!(
        super::CrewRefusal::find(&error).map(super::CrewRefusal::code),
        Some("crew_outcome_unknown"),
        "{error:#}"
    );
    assert!(!manager.workspace_deleted("stopped-connection"));
}

/// OW-5, L7: a verified `hello` that says the workspace is deleted (its server counting down to
/// the erase) marks the connection deleted, at a Connect and at a heartbeat alike, and nothing
/// dials it again.
#[tokio::test]
async fn a_hello_that_says_the_workspace_was_deleted_ends_the_connection_for_good() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "workspace-deleted-hello-connect",
        &["serve", "serve"],
        fast(Duration::from_millis(50)),
    )
    .await;
    fs::write(f.root.join("hello-deleted"), "").unwrap();
    let refused = f.manager.connect(CONNECTION_ID).await.unwrap_err();
    assert_deleted_refusal(&refused);
    assert!(f.manager.workspace_deleted(CONNECTION_ID));
    assert!(!f
        .manager
        .transports
        .lock()
        .await
        .contains_key(CONNECTION_ID));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1);
    drop(f);

    // The heartbeat of an idle member who was connected when the host deleted it.
    let f = fixture(
        "workspace-deleted-hello-heartbeat",
        &["serve", "serve"],
        fast(Duration::from_millis(50)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert!(!f.manager.workspace_deleted(CONNECTION_ID));
    fs::write(f.root.join("hello-deleted"), "").unwrap();
    let manager = Arc::clone(&f.manager);
    until(async || status(&manager).await == ("disconnected".to_owned(), Some(DELETED.to_owned())))
        .await;
    assert!(f.manager.workspace_deleted(CONNECTION_ID));
    assert_eq!(error_code(&f.manager).await, Some("crew_workspace_deleted"));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 1, "never dialled again");
    assert!(
        requests(&f.root)
            .iter()
            .all(|(spawn, method)| *spawn == 1 && method == "hello"),
        "{:?}",
        requests(&f.root)
    );
}

/// A device of the person's account that this computer has not seen.
const LAPTOP: &str = "ABCD ABCD ABCD ABCD";
/// Another, added while this computer was offline.
const DESKTOP: &str = "1234 5678 9ABC DEF0";

/// From now on `workspace.snapshot` lists the account's devices: this computer's own and each
/// of `others`, added by account sign-in (AO-10).
fn list_devices(root: &Path, others: &[&str]) {
    let own = biorouter_crew::invitation::grouped_fingerprint(&connection().device_id);
    let mut devices = vec![json!({"fingerprint": own, "added_via": "invitation", "added_at": 1})];
    devices.extend(others.iter().zip(2u64..).map(|(fingerprint, at)| {
        json!({"fingerprint": fingerprint, "added_via": "account", "added_at": at})
    }));
    let snapshot = json!({
        "workspace": {"id": WORKSPACE_ID, "name": "lab"},
        "actor": {"id": "principal-crew", "username": "crew", "devices": devices},
    })
    .to_string();
    assert!(!snapshot.contains('\'') && !snapshot.contains('%'));
    fs::write(root.join("devices-snapshot"), snapshot).unwrap();
}

/// The fingerprints of the devices the connection reports as new.
async fn reported(manager: &CrewManager) -> Vec<String> {
    manager
        .new_devices(CONNECTION_ID)
        .await
        .unwrap()
        .into_iter()
        .map(|device| device.fingerprint)
        .collect()
}

/// AO-10: a device added while this computer was disconnected is reported as soon as a person
/// connects, before anything else reads a snapshot, with one read. A connection whose devices
/// this computer never saw reads nothing at its connect.
#[tokio::test]
async fn a_device_added_while_disconnected_is_reported_at_the_next_connect() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("devices-at-connect", &["serve", "serve"], quiet()).await;
    list_devices(&f.root, &[LAPTOP]);
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert_eq!(methods_on(&f.root, 1), ["hello"], "nothing watched yet");
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    assert!(
        reported(&f.manager).await.is_empty(),
        "the first read reports nothing"
    );
    f.manager.disconnect(CONNECTION_ID).await.unwrap();

    list_devices(&f.root, &[LAPTOP, DESKTOP]);
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert_eq!(reported(&f.manager).await, [DESKTOP]);
    let device = &f.manager.new_devices(CONNECTION_ID).await.unwrap()[0];
    assert_eq!(
        (device.added_via.as_deref(), device.added_at),
        (Some("account"), Some(3))
    );
    assert_eq!(
        methods_on(&f.root, 2),
        ["hello", "auth.challenge", "workspace.snapshot"],
        "one read at the connect"
    );
}

/// AO-10 after a keepalive re-dial: the membership read is the snapshot for a connection whose
/// devices this computer watches, so a device added while the bridge was down is reported
/// with the one request a re-dial already makes.
#[tokio::test]
async fn a_redial_reports_a_device_added_while_the_bridge_was_down() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    // Bridge 1 answers the connect's hello and one signed read, then drops at the next
    // heartbeat; bridge 2 serves.
    let f = fixture(
        "devices-at-redial",
        &["drop-after-3", "serve"],
        fast(Duration::from_millis(30)),
    )
    .await;
    list_devices(&f.root, &[LAPTOP]);
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    list_devices(&f.root, &[LAPTOP, DESKTOP]);
    let manager = Arc::clone(&f.manager);
    until(async || reported(&manager).await == [DESKTOP]).await;
    let redialled = methods_on(&f.root, 2);
    assert_eq!(
        redialled[..3],
        ["hello", "auth.challenge", "workspace.snapshot"],
        "the re-dial's own hello, then the snapshot as its membership check"
    );
    assert!(
        !redialled.iter().any(|method| method == "profile.suggest"),
        "{redialled:?}"
    );
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// The pid of spawn `n`, once it hangs (see `hang-before-auth`).
async fn hung(root: &Path, n: usize) -> i32 {
    let file = root.join(format!("hung-{n}"));
    let mut pid = None;
    until(async || {
        pid = fs::read_to_string(&file)
            .ok()
            .and_then(|text| text.trim().parse().ok());
        pid.is_some()
    })
    .await;
    pid.unwrap()
}

/// The pid of bridge `n`, which was started.
fn pid_of(root: &Path, n: usize) -> i32 {
    let pid = fs::read_to_string(root.join(format!("pid-{n}"))).unwrap();
    pid.trim().parse().unwrap()
}

fn runs(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// `answer`, which must come within `limit`: at once for what waits on no network, four seconds
/// and a little for a request, and in no case a dial's or a check's own 45 s.
async fn within<T>(limit: Duration, what: &str, answer: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(limit, answer)
        .await
        .unwrap_or_else(|_| panic!("{what} took longer than {limit:?}"))
}

const AT_ONCE: Duration = Duration::from_secs(3);
const A_REQUEST: Duration = Duration::from_secs(8);

/// The refusal of a request while its connection is dialled: nothing was sent.
fn assert_reconnecting(error: &anyhow::Error) {
    let refused = CrewRefusal::find(error).unwrap_or_else(|| panic!("typed: {error:#}"));
    assert_eq!(refused.code(), refusal::RECONNECTING, "{error:#}");
}

/// The saved connection under another name, as the edit window sends it.
async fn renamed(f: &Fixture) -> SaveConnection {
    let c = f.manager.connection(CONNECTION_ID).await.unwrap();
    SaveConnection {
        preparation_id: None,
        name: "renamed".into(),
        ssh_target: c.ssh_target,
        port: c.port,
        identity_file: c.identity_file,
        proxy_jump: c.proxy_jump,
        socket_path: c.socket_path,
        owner_uid: c.owner_uid,
        workspace_id: c.workspace_id,
        workspace_public_key: c.workspace_public_key,
        remote_root: c.remote_root,
        remote_execution: c.remote_execution,
        remote_access: c.remote_access,
        cluster_connection_id: Some(c.cluster_connection_id),
        mode: c.mode,
        institution_id: c.institution_id,
    }
}

/// A dropped bridge is retired before it is dialled again, so a list says at once that the
/// workspace is not connected, however long the dial takes.
#[tokio::test]
async fn a_list_answers_while_a_dial_hangs() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "list-while-dialling",
        &["drop-after-1", "hang-before-auth"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    hung(&f.root, 2).await;
    for _ in 0..5 {
        let listed = within(AT_ONCE, "the list", f.manager.list()).await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, "disconnected", "it is not connected now");
        assert!(listed[0].last_error.is_some(), "and says what happened");
    }
}

#[tokio::test]
async fn a_signed_request_never_waits_for_a_dial() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "request-while-dialling",
        &["drop-after-1", "hang-before-auth"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    hung(&f.root, 2).await;
    let before = requests(&f.root).len();
    let error = within(
        A_REQUEST,
        "the request",
        f.manager
            .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None),
    )
    .await
    .unwrap_err();
    assert_reconnecting(&error);
    assert_eq!(requests(&f.root).len(), before, "nothing was sent");
}

/// The bridge is still there and says nothing, as after a sleep. A request never checks it
/// itself: it waits a moment for the keepalive's check, then says that Crew is reconnecting.
#[tokio::test]
async fn a_request_on_a_frozen_bridge_answers_in_four_seconds() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        request_wait: KeepaliveTiming::default().request_wait,
        ..slept()
    };
    let f = fixture("frozen-bridge", &["freeze-after-1"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    // The second one meets the first one's check, and waits no longer for it.
    for _ in 0..2 {
        let error = within(
            A_REQUEST,
            "the request",
            f.manager
                .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None),
        )
        .await
        .unwrap_err();
        assert_reconnecting(&error);
    }
    assert_eq!(
        methods_on(&f.root, 1),
        ["hello", "hello"],
        "one check, and no request"
    );
}

/// A request that a person approved for the connection as it was then keeps everybody else from
/// changing it while it is sent, and a silent bridge can be asked for 45 s whether it still
/// answers. The request waits for that as briefly as any other, and nobody waits for it.
#[tokio::test]
async fn a_bound_request_on_a_silent_bridge_keeps_nobody_waiting() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        request_wait: KeepaliveTiming::default().request_wait,
        ..slept()
    };
    for meanwhile in ["disconnected", "cancelled", "nothing"] {
        let label = format!("bound-{meanwhile}");
        let f = fixture(&label, &["freeze-after-1"], timing).await;
        f.manager.connect(CONNECTION_ID).await.unwrap();
        let seen = f.manager.connection(CONNECTION_ID).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        let manager = Arc::clone(&f.manager);
        let asks = tokio::spawn(async move {
            manager
                .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
                .await
        });
        let bridge = f.manager.transports.lock().await[CONNECTION_ID].clone();
        until(async || f.manager.is_being_checked(&bridge)).await;

        let cancel = CancellationToken::new();
        let post = {
            let (manager, cancel) = (Arc::clone(&f.manager), cancel.clone());
            tokio::spawn(async move {
                let post = json!({"channel_id": "general", "body": "hello"});
                manager.post_message_bound(&seen, post, None, &cancel).await
            })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!post.is_finished(), "it waits");
        match meanwhile {
            "disconnected" => within(AT_ONCE, "Disconnect", f.manager.disconnect(CONNECTION_ID))
                .await
                .unwrap(),
            "cancelled" => cancel.cancel(),
            _ => {}
        }
        let limit = if meanwhile == "nothing" {
            A_REQUEST
        } else {
            AT_ONCE
        };
        let error = within(limit, "the post", post).await.unwrap().unwrap_err();
        match meanwhile {
            "disconnected" => {
                let refused = CrewRefusal::find(&error).expect("typed");
                assert_eq!(refused.code(), refusal::NOT_CONNECTED);
            }
            "cancelled" => assert!(error.to_string().contains("cancelled"), "{error:#}"),
            _ => assert_reconnecting(&error),
        }
        if meanwhile != "disconnected" {
            // A check that began in between, when the guard is already held.
            let _guard = f.manager.connection_guard(CONNECTION_ID).await.unwrap();
            let mut patience = f.manager.patience();
            let bridge = f.manager.published_bridge(CONNECTION_ID, &mut patience);
            let bridge = within(A_REQUEST, "the bridge", bridge).await;
            assert_reconnecting(&bridge.err().expect("it is silent"));
        }
        asks.await.unwrap().unwrap_err();
        assert_eq!(methods_on(&f.root, 1), ["hello", "hello"], "nothing sent");
    }
}

/// Between the workspace's first answer and the moment its bridge counts, the person may have
/// acted, here or in another process. The keeper's dial looks at both once more.
#[tokio::test]
async fn a_dial_looks_again_before_its_bridge_counts() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture("looks-again", &[], quiet()).await;
    let keeper = Arc::clone(f.manager.keeper().unwrap());
    let dialler = f.manager.keepers_parts().unwrap().dialler;
    f.manager
        .choices
        .choose(CONNECTION_ID, Change::Want)
        .unwrap();
    let dial = async |meanwhile: &dyn Fn()| {
        let route = dialler.route(CONNECTION_ID).await.unwrap();
        let generation = keeper.take_over(CONNECTION_ID);
        let bridge = spawns(&f.root) + 1;
        // What makes the bridge count needs this guard, and the greeting does not.
        let guard = f.manager.connection_guard(CONNECTION_ID).await.unwrap();
        let dial = dialler.dial(CONNECTION_ID, &route, generation, keeper::By::Timer);
        let act = async {
            until(async || methods_on(&f.root, bridge) == ["hello"]).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            meanwhile();
            drop(guard);
        };
        let (tried, ()) = tokio::join!(dial, act);
        let up = f.manager.transports.lock().await.len();
        (tried.result.is_ok(), up, status(&f.manager).await.0)
    };
    let refused = (false, 0, "disconnected".to_owned());

    let elsewhere = stay_connected::StayConnected::new(f.manager.root.clone());
    let disconnect = || elsewhere.choose(CONNECTION_ID, Change::Unwant).unwrap();
    assert_eq!(dial(&disconnect).await, refused, "disconnected elsewhere");
    elsewhere.choose(CONNECTION_ID, Change::Want).unwrap();
    let act = || _ = keeper.take_over(CONNECTION_ID);
    assert_eq!(dial(&act).await, refused, "the person acts on it here");
    let kept = (true, 1, "connected".to_owned());
    assert_eq!(dial(&|| ()).await, kept);
}

#[tokio::test]
async fn a_disconnect_ends_a_hanging_dial_at_once() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "disconnect-while-dialling",
        &["drop-after-1", "hang-before-auth"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let dial = hung(&f.root, 2).await;
    within(AT_ONCE, "Disconnect", f.manager.disconnect(CONNECTION_ID))
        .await
        .unwrap();
    until(async || !runs(dial)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 2, "and nothing dials it again");
    assert_eq!(status(&f.manager).await.0, "disconnected");
}

/// A sign-in window has the connection to itself: the daemon's dial ends, and none begins until
/// the window is closed.
#[tokio::test]
async fn opening_a_sign_in_cancels_the_background_dial() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = sign_in_fixture(
        "sign-in-while-dialling",
        &["drop-after-1", "hang-before-auth", "serve"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let dial = hung(&f.root, 2).await;
    let [request, controller] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
    let session = within(
        AT_ONCE,
        "opening the sign-in",
        authentication::prepare(CONNECTION_ID, &request, &controller, 80, 24),
    )
    .await
    .unwrap();
    until(async || !runs(dial)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(spawns(&f.root), 2, "no dial beside the window");
    // Closed without signing in: the workspace is still wanted.
    authentication::detach(&session.authentication_id, &controller)
        .await
        .unwrap();
    until(async || status(&f.manager).await.0 == "connected").await;
    assert_eq!(spawns(&f.root), 3);
}

/// The person's Connect goes first, and what the daemon's own dial would still have said about
/// this connection no longer counts.
#[tokio::test]
async fn a_late_failure_after_a_connect_changes_nothing() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = fixture(
        "late-failure",
        &["drop-after-1", "hang-before-auth", "serve"],
        fast(Duration::from_millis(60)),
    )
    .await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let dial = hung(&f.root, 2).await;
    within(AT_ONCE, "Connect", f.manager.connect(CONNECTION_ID))
        .await
        .unwrap();
    until(async || !runs(dial)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
    assert_eq!(spawns(&f.root), 3, "the person's bridge is the one kept");
}

/// A save, a setup's save and a sign-in each connect at their end. When that connect fails for a
/// passing reason, the daemon goes on trying, as after a Connect.
#[tokio::test]
async fn a_failed_save_setup_or_handoff_is_followed_by_a_try() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut never = Vec::new();
    // The hand-off first: the one manager of this process keeps the folder it was made with.
    for what in ["handoff", "save", "setup"] {
        let (f, dials) = if what == "handoff" {
            let f = sign_in_fixture("failed-handoff", &["unreachable", "serve"], timing).await;
            let error = sign_in(CONNECTION_ID).await.unwrap_err();
            assert!(error.is::<authentication::HandoffFailed>(), "{error:?}");
            (f, 2)
        } else {
            let plan = ["serve", "unreachable", "serve"];
            let f = fixture(&format!("failed-{what}"), &plan, timing).await;
            // A save checks the server group's ID, which the other tests never need.
            f.manager.registry.lock().await.connections[0].cluster_connection_id =
                uuid::Uuid::new_v4().to_string();
            f.manager.connect(CONNECTION_ID).await.unwrap();
            let saved = if what == "save" {
                f.manager.update(CONNECTION_ID, renamed(&f).await).await
            } else {
                let input = renamed(&f).await;
                f.manager.save_keeping_master(CONNECTION_ID, input).await
            };
            assert_eq!(saved.unwrap().status, "disconnected", "{what}");
            (f, 3)
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while status(&f.manager).await != ("connected".into(), None) {
            if tokio::time::Instant::now() > deadline {
                let keeper = f.manager.keeper.get();
                let link = keeper.map(|keeper| keeper.view(CONNECTION_ID));
                never.push((what, status(&f.manager).await, link, spawns(&f.root)));
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(spawns(&f.root) <= dials, "{what}");
    }
    assert!(
        never.is_empty(),
        "never tried again after a failed {never:?}"
    );
}

/// Sign in to `id` through its window, as a person would, until Crew has taken the sign-in over
/// or could not.
async fn sign_in(id: &str) -> Result<()> {
    sign_in_typing(id, "").await
}

/// [`sign_in`], where the person types `answer` in its window.
async fn sign_in_typing(id: &str, answer: &str) -> Result<()> {
    let [request, controller] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
    let session = authentication::prepare(id, &request, &controller, 80, 24).await?;
    let _output = authentication::attach(&session.authentication_id, &controller).await?;
    if !answer.is_empty() {
        authentication::input(&session.authentication_id, &controller, answer)?;
    }
    for _ in 0..200 {
        if authentication::handoff(&session.authentication_id, &controller).await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the sign-in was never taken over");
}

/// Another service on `f`'s profile that keeps what the person wants connected, from its start.
/// In place of `f.manager`, it is the same service after a restart.
fn another_service(f: &Fixture, timing: KeepaliveTiming) -> Arc<CrewManager> {
    let service = CrewManager::shared(f.manager.root.clone()).unwrap();
    service.set_keepalive_timing(timing);
    service.keeper().unwrap().keep_all();
    service
}

/// What `stay-connected.json` says about the fixture's connection.
fn saved_choice(f: &Fixture) -> Option<stay_connected::Choice> {
    let bytes = fs::read(f.manager.root.join(stay_connected::FILE)).ok()?;
    let saved: stay_connected::Saved = serde_json::from_slice(&bytes).unwrap();
    saved.connections.get(CONNECTION_ID).cloned()
}

fn is_wanted(f: &Fixture) -> bool {
    saved_choice(f).is_some_and(|choice| choice.wanted && choice.ended.is_none())
}

/// Several gaps and looks at the file, in which nothing may be dialled.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

#[tokio::test]
async fn a_disconnect_survives_a_restart() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut f = fixture("disconnect-restart", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    // Wanted: after a restart it comes back by itself.
    f.manager = another_service(&f, timing);
    until(async || status(&f.manager).await.0 == "connected").await;
    assert_eq!(spawns(&f.root), 2);

    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    assert!(!is_wanted(&f));
    f.manager = another_service(&f, timing);
    a_while().await;
    assert_eq!(spawns(&f.root), 2, "the person disconnected it");
    assert_eq!(status(&f.manager).await.0, "disconnected");
    assert!(!owed(&f.manager));
}

/// A finished sign-in is a Connect, though it never passes through one.
#[tokio::test]
async fn a_sign_in_after_a_disconnect_is_wanted_after_a_restart() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("sign-in-restart", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    assert!(!is_wanted(&f));
    sign_in(CONNECTION_ID).await.unwrap();
    assert!(is_wanted(&f));
    assert_eq!(spawns(&f.root), 2);
    let restarted = another_service(&f, timing);
    until(async || status(&restarted).await.0 == "connected").await;
    assert_eq!(spawns(&f.root), 3);
}

/// Disconnect is pressed while Crew takes a finished sign-in over. The Disconnect came last.
#[tokio::test]
async fn a_disconnect_during_a_handoff_stands() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("disconnect-handoff", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    let [request, controller] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
    let session = authentication::prepare(CONNECTION_ID, &request, &controller, 80, 24)
        .await
        .unwrap();
    let id = session.authentication_id;
    let _output = authentication::attach(&id, &controller).await.unwrap();
    let master = f
        .root
        .join(format!("master-{}", socket_of(&f, CONNECTION_ID)));
    until(async || master.exists()).await;
    let asked = f.root.join("slow-check");
    fs::write(&asked, "").unwrap();
    let disconnect = async {
        until(async || !asked.exists()).await;
        f.manager.disconnect(CONNECTION_ID).await
    };
    let (handed_off, disconnected) =
        tokio::join!(authentication::handoff(&id, &controller), disconnect);
    disconnected.unwrap();
    assert!(!matches!(handed_off, Ok(true)), "it is not connected");
    assert!(!is_wanted(&f));
    assert_eq!(status(&f.manager).await, ("disconnected".into(), None));
    a_while().await;
    assert!(f.manager.transports.lock().await.is_empty());
    assert_eq!(spawns(&f.root), 1, "nor was it dialled");
}

/// The choice holds and the person hears that it could not be saved. It is saved as soon as
/// that works again, without another word from them.
#[tokio::test]
async fn a_disconnect_that_cannot_be_saved_says_so() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut f = fixture("disconnect-unsaved", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    // Nothing else is left to save, which would take the choice along.
    until(async || saved_choice(&f).is_some_and(|choice| choice.up_at.is_some())).await;
    // A folder where the lock file goes: no choice can be saved, and everything else can.
    let lock = f.manager.root.join("stay-connected.lock");
    until(async || fs::remove_file(&lock).is_ok() && fs::create_dir(&lock).is_ok()).await;
    let error = f.manager.disconnect(CONNECTION_ID).await.unwrap_err();
    let refused = CrewRefusal::find(&error).expect("typed");
    assert_eq!(refused.code(), "crew_disconnect_not_saved");
    assert_eq!(
        refused.to_string(),
        "Disconnected for now. Crew couldn’t save this, so it may connect again when Biorouter \
         restarts."
    );
    assert_eq!(status(&f.manager).await.0, "disconnected");
    a_while().await;
    assert_eq!(spawns(&f.root), 1, "and it holds");
    assert!(is_wanted(&f), "as the file still says");

    fs::remove_dir(&lock).unwrap();
    until(async || !is_wanted(&f)).await;
    f.manager = another_service(&f, timing);
    a_while().await;
    assert_eq!(spawns(&f.root), 1);
}

/// The removal holds in this process, as every one does. It could not be written, so the
/// connection is there again after a restart, and off.
#[tokio::test]
async fn a_failed_removal_stays_off() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut f = fixture("failed-removal", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let lock = f.manager.root.join("connections.lock");
    until(async || fs::remove_file(&lock).is_ok() && fs::create_dir(&lock).is_ok()).await;
    f.manager.remove(CONNECTION_ID).await.unwrap_err();
    assert!(f.manager.transports.lock().await.is_empty());
    a_while().await;
    assert_eq!(spawns(&f.root), 1);

    fs::remove_dir(&lock).unwrap();
    f.manager = another_service(&f, timing);
    a_while().await;
    assert_eq!(status(&f.manager).await.0, "disconnected");
    assert_eq!(spawns(&f.root), 1, "what the person removed is not dialled");
    assert_eq!(saved_choice(&f).map(|choice| choice.wanted), Some(false));
    // The next try works, and leaves nothing behind.
    f.manager.remove(CONNECTION_ID).await.unwrap();
    assert_eq!(saved_choice(&f), None);
}

#[tokio::test]
async fn a_disconnect_in_one_service_closes_the_bridge_in_the_other() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = fixture("disconnect-elsewhere", &["serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let other = another_service(&f, timing);
    until(async || status(&other).await.0 == "connected").await;
    assert_eq!(spawns(&f.root), 2, "each has its own");

    other.disconnect(CONNECTION_ID).await.unwrap();
    until(async || status(&f.manager).await.0 == "disconnected").await;
    assert!(f.manager.transports.lock().await.is_empty());
    assert!(!owed(&f.manager));
    a_while().await;
    assert_eq!(spawns(&f.root), 2, "nor is it dialled again");

    // A file that cannot be read says nothing about anybody: what is up stays up.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    fs::write(f.manager.root.join(stay_connected::FILE), b"{").unwrap();
    a_while().await;
    assert_eq!(status(&f.manager).await.0, "connected");
}

#[tokio::test]
async fn an_ended_membership_is_never_dialled_after_a_restart() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut f = fixture("ended-restart", &["member-then-revoked", "serve"], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    let read = |manager: Arc<CrewManager>| async move {
        manager
            .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
            .await
    };
    read(Arc::clone(&f.manager)).await.unwrap();
    // The next service must know it too, or the first refusal there would read as that of a
    // computer that never joined.
    until(async || saved_choice(&f).is_some_and(|choice| choice.member)).await;
    read(Arc::clone(&f.manager)).await.unwrap_err();
    assert!(membership_ended(&f.manager).await);
    until(async || saved_choice(&f).is_some_and(|choice| choice.ended.is_some())).await;
    let choice = saved_choice(&f).unwrap();
    assert_eq!(choice.ended, Some(stay_connected::Ended::Membership));
    assert!(!choice.member, "it has to join again");

    f.manager = another_service(&f, timing);
    a_while().await;
    assert_eq!(spawns(&f.root), 1);
    // Only the person tries it again.
    f.manager.connect(CONNECTION_ID).await.unwrap();
    assert!(is_wanted(&f));
}

/// The workspace says on the new bridge that the account is no longer in, before the connection
/// ever reads as connected, and without a signature: the device key may be behind a question.
#[tokio::test]
async fn a_membership_ended_while_off_is_found_by_the_first_dial() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    for (role, plan) in [
        ("removed", ["account-member", "account-removed"]),
        ("none", ["account-member", "account-none"]),
    ] {
        let mut f = fixture(&format!("ended-while-off-{role}"), &plan, timing).await;
        f.manager.connect(CONNECTION_ID).await.unwrap();
        f.manager
            .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
            .await
            .unwrap();
        until(async || saved_choice(&f).is_some_and(|choice| choice.member)).await;

        f.manager = another_service(&f, timing);
        until(async || {
            assert_ne!(status(&f.manager).await.0, "connected", "{role}");
            saved_choice(&f).is_some_and(|choice| choice.ended.is_some())
        })
        .await;
        assert_eq!(methods_on(&f.root, 2), ["hello", "account.status"]);
        assert!(membership_ended(&f.manager).await, "{role}");
        a_while().await;
        assert_eq!(spawns(&f.root), 2, "{role}: once is enough");
    }

    // Still a member, or never one: the answer changes nothing.
    for (role, was_member) in [("member", true), ("none", false)] {
        let plan = format!("account-{role}");
        let mut f = fixture(&format!("still-{role}"), &["account-member", &plan], timing).await;
        f.manager.connect(CONNECTION_ID).await.unwrap();
        if was_member {
            f.manager
                .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
                .await
                .unwrap();
            until(async || saved_choice(&f).is_some_and(|choice| choice.member)).await;
        }
        f.manager = another_service(&f, timing);
        until(async || status(&f.manager).await.0 == "connected").await;
        let asked = methods_on(&f.root, 2).contains(&"account.status".to_owned());
        assert_eq!(asked, was_member);
        assert!(is_wanted(&f));
    }
}

/// Closing the window says nothing about whether the person wants the workspace connected.
#[tokio::test]
async fn closing_the_sign_in_window_keeps_the_choice() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("closed-window", &["serve"], timing).await;
    let open_and_close = async || {
        let [request, controller] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
        let session = authentication::prepare(CONNECTION_ID, &request, &controller, 80, 24)
            .await
            .unwrap();
        let _output = authentication::attach(&session.authentication_id, &controller)
            .await
            .unwrap();
        authentication::cancel_and_disconnect(&session.authentication_id, &controller)
            .await
            .unwrap();
    };
    f.manager.connect(CONNECTION_ID).await.unwrap();
    open_and_close().await;
    assert!(is_wanted(&f));
    until(async || status(&f.manager).await.0 == "connected").await;

    f.manager.disconnect(CONNECTION_ID).await.unwrap();
    let before = spawns(&f.root);
    open_and_close().await;
    assert!(!is_wanted(&f));
    a_while().await;
    assert_eq!(spawns(&f.root), before);
}

/// This computer's clock, which a test sends ahead as a sleep does.
#[derive(Default)]
struct SleepyClock(std::sync::atomic::AtomicU64);

impl SleepyClock {
    fn sleep(&self, for_long: Duration) {
        let ahead = for_long.as_secs();
        self.0.fetch_add(ahead, std::sync::atomic::Ordering::SeqCst);
    }
}

impl keeper::Clock for SleepyClock {
    fn now(&self) -> Duration {
        let ahead = self.0.load(std::sync::atomic::Ordering::SeqCst);
        keeper::WallClock.now() + Duration::from_secs(ahead)
    }
}

/// Give `f`'s keeper such a clock. Comes before anything that starts the keeper.
fn sleepy_clock(f: &Fixture) -> Arc<SleepyClock> {
    let clock = Arc::new(SleepyClock::default());
    let mut parts = f.manager.keepers_parts().unwrap();
    parts.clock = clock.clone();
    let keeper = keeper::Keeper::start(parts);
    assert!(f.manager.keeper.set(keeper).is_ok(), "started already");
    clock
}

fn link_state(manager: &CrewManager) -> LinkState {
    state_of(manager, CONNECTION_ID)
}

fn state_of(manager: &CrewManager, id: &str) -> LinkState {
    manager.keeper().unwrap().view(id).state
}

/// The network or the server let go of the bridge during a sleep, and this end was never told:
/// `ssh` still runs. The bridge is asked, and another is dialled beside it long before the
/// question's own limit, also when the heartbeat was asking already.
#[tokio::test]
async fn a_clock_gap_replaces_a_silent_bridge() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    for (label, idle) in [
        ("clock-gap", Duration::from_secs(600)),
        ("clock-gap-heartbeat", Duration::from_millis(80)),
    ] {
        let timing = KeepaliveTiming {
            tick: Duration::from_millis(200),
            idle,
            ..request_finds(Duration::from_millis(300))
        };
        let f = fixture(label, &["freeze-after-1", "serve"], timing).await;
        let clock = sleepy_clock(&f);
        f.manager.connect(CONNECTION_ID).await.unwrap();
        a_while().await;
        assert_eq!(spawns(&f.root), 1, "{label}: no gap, no question");
        clock.sleep(Duration::from_secs(300));
        until(async || spawns(&f.root) == 2 && link_state(&f.manager) == LinkState::Connected)
            .await;
        until(async || !runs(pid_of(&f.root, 1))).await;
        f.manager
            .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
            .await
            .unwrap();
        assert!(methods_on(&f.root, 2).contains(&"workspace.snapshot".to_owned()));
        assert_eq!(status(&f.manager).await, ("connected".into(), None));
        assert_eq!(spawns(&f.root), 2, "{label}");
    }
}

/// A slow network after a sleep: what is dialled beside the bridge has no better luck, and the
/// bridge answers in the end. It is kept, and the other `ssh` ends.
#[tokio::test]
async fn a_slow_bridge_survives_a_wake() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = KeepaliveTiming {
        tick: Duration::from_millis(200),
        ..request_finds(Duration::from_millis(300))
    };
    let plan = ["wait-after-1", "hang-before-auth"];
    let f = fixture("slow-bridge", &plan, timing).await;
    let clock = sleepy_clock(&f);
    f.manager.connect(CONNECTION_ID).await.unwrap();
    clock.sleep(Duration::from_secs(300));
    let beside = hung(&f.root, 2).await;
    assert_eq!(link_state(&f.manager), LinkState::Reconnecting);
    // It answers now, and not after some seconds: a busy computer may need longer to dial.
    fs::write(f.root.join("go-on"), "").unwrap();
    until(async || link_state(&f.manager) == LinkState::Connected).await;
    until(async || !runs(beside)).await;
    assert!(runs(pid_of(&f.root, 1)));
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
    assert!(methods_on(&f.root, 1).contains(&"workspace.snapshot".to_owned()));
    a_while().await;
    assert_eq!(spawns(&f.root), 2);
    assert_eq!(status(&f.manager).await, ("connected".into(), None));
}

/// Other workspaces on the fixture's server, and one there under another account.
const SECOND: &str = "second-connection";
const THIRD: &str = "third-connection";
const ELSEWHERE: &str = "elsewhere-connection";

/// Save another connection like the fixture's, with `change` made to it.
async fn also_saved(f: &Fixture, id: &str, change: impl FnOnce(&mut Connection)) {
    let mut saved = connection();
    saved.id = id.into();
    change(&mut saved);
    f.manager.registry.lock().await.connections.push(saved);
    f.manager
        .write_credential(&format!("device:{id}"), &hex(&device_key().to_bytes()))
        .unwrap();
}

/// From now on the fixture's server takes nobody who has not signed in.
fn needs_a_sign_in(root: &Path) {
    fs::write(root.join("needs-sign-in"), "").unwrap();
}

/// [`sign_in`], with the control socket OpenSSH leaves for others to go over.
async fn sign_in_for_others(f: &Fixture, id: &str) -> Result<()> {
    let socket = f.manager.control_path(id).unwrap();
    let _ = fs::remove_file(&socket);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    sign_in(id).await
}

/// The name of `id`'s own control socket.
fn socket_of(f: &Fixture, id: &str) -> String {
    let socket = f.manager.control_path(id).unwrap();
    socket.file_name().unwrap().to_string_lossy().into_owned()
}

/// The process that is `id`'s sign-in.
fn signed_in_as(f: &Fixture, id: &str) -> i32 {
    let master = f.root.join(format!("master-{}", socket_of(f, id)));
    fs::read_to_string(master).unwrap().trim().parse().unwrap()
}

/// The socket that bridge `n` went over, if it went over one.
fn went_over(root: &Path, n: usize) -> Option<String> {
    let over = fs::read_to_string(root.join(format!("over-{n}"))).ok()?;
    Some(over.trim().to_owned())
}

fn end_bridge(root: &Path, n: usize) {
    unsafe { libc::kill(pid_of(root, n), libc::SIGKILL) };
}

async fn is_up(manager: &CrewManager, id: &str) -> bool {
    manager.connection(id).await.unwrap().status == "connected"
}

/// The person signs in once, for one workspace. Everything that waited for the same sign-in
/// goes over it, without a word to them; an account they did not sign in to still waits.
#[tokio::test]
async fn one_sign_in_brings_back_every_workspace_on_that_login() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("one-sign-in", &[], timing).await;
    also_saved(&f, SECOND, |_| ()).await;
    also_saved(&f, THIRD, |_| ()).await;
    also_saved(&f, ELSEWHERE, |c| {
        c.ssh_target = "other-login@example.test".into();
    })
    .await;
    needs_a_sign_in(&f.root);
    for id in [CONNECTION_ID, SECOND, THIRD, ELSEWHERE] {
        f.manager.connect(id).await.unwrap_err();
        assert_eq!(state_of(&f.manager, id), LinkState::NeedsYou);
    }
    let asked = spawns(&f.root);

    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    for id in [SECOND, THIRD] {
        until(async || is_up(&f.manager, id).await).await;
    }
    a_while().await;
    let shared = Some(socket_of(&f, CONNECTION_ID));
    for n in asked + 1..=asked + 3 {
        assert_eq!(went_over(&f.root, n), shared, "bridge {n}");
    }
    assert_eq!(spawns(&f.root), asked + 3, "and nothing else was tried");
    let elsewhere = state_of(&f.manager, ELSEWHERE);
    assert_eq!(elsewhere, LinkState::NeedsYou);
    for id in [CONNECTION_ID, SECOND, THIRD] {
        f.manager.disconnect(id).await.unwrap();
    }
}

/// A login that said nothing twice, perhaps because it waits for a phone, is left alone until
/// the person has signed in to it, for whichever workspace.
#[tokio::test]
async fn a_sibling_connecting_wakes_a_silent_login() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("silent-sibling", &[], timing).await;
    also_saved(&f, SECOND, |_| ()).await;
    f.manager.connect(SECOND).await.unwrap();
    let c = connection();
    let mut args = transport::ssh_args(&c, &f.manager.control_path(SECOND).unwrap());
    args.push(c.ssh_target.clone());
    let route = ssh_policy::checked_route(&args, &c.ssh_target).await;
    let login = route.unwrap()[0].login();
    f.manager
        .choices
        .change(|saved| saved.logins.entry(login.clone()).or_default().silent = 2)
        .unwrap();
    needs_a_sign_in(&f.root);
    end_bridge(&f.root, 1);
    until(async || state_of(&f.manager, SECOND) == LinkState::NeedsYou).await;
    a_while().await;
    assert_eq!(spawns(&f.root), 1, "a silent login is not dialled");

    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    until(async || is_up(&f.manager, SECOND).await).await;
    assert_eq!(spawns(&f.root), 3);
    assert_eq!(went_over(&f.root, 3), Some(socket_of(&f, CONNECTION_ID)));
    for id in [CONNECTION_ID, SECOND] {
        f.manager.disconnect(id).await.unwrap();
    }
}

/// The sign-in ends between the look at it and the dial. `ssh` would sign in afresh by itself,
/// where a server may ask or refuse, and nothing of what the keeper allows would hold.
#[tokio::test]
async fn a_dead_shared_sign_in_never_signs_in_afresh() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("dead-sign-in", &[], timing).await;
    also_saved(&f, SECOND, |c| c.proxy_jump = Some("gate".into())).await;
    needs_a_sign_in(&f.root);
    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    f.manager.connect(SECOND).await.unwrap();
    assert_eq!(spawns(&f.root), 2);

    fs::write(f.root.join("ends-when-asked"), "").unwrap();
    end_bridge(&f.root, 2);
    until(async || state_of(&f.manager, SECOND) == LinkState::NeedsYou).await;
    a_while().await;
    assert_eq!(spawns(&f.root), 4);
    let args = |n: usize| fs::read_to_string(f.root.join(format!("args-{n}"))).unwrap();
    let has = |n: usize, arg: &str| args(n).lines().any(|line| line == arg);
    assert!(has(3, "ProxyCommand=false") && !has(3, "-J"), "{}", args(3));
    assert_eq!(went_over(&f.root, 3), None);
    // Then the keeper's own dial, which counts as every sign-in with nobody there does.
    assert!(!has(4, "ProxyCommand=false") && has(4, "-J"), "{}", args(4));
    assert_eq!(refused(&f), [1], "only the second one asked the server");
    let saved = f.manager.choices.read();
    assert!(saved
        .servers
        .values()
        .all(|server| server.closed_at.is_empty()));
}

/// On a busy computer the sign-in may not answer in time. It is still there for the next dial.
#[tokio::test]
async fn a_sign_in_that_answers_too_late_is_not_forgotten() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("late-sign-in", &[], timing).await;
    also_saved(&f, SECOND, |_| ()).await;
    needs_a_sign_in(&f.root);
    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    fs::write(f.root.join("silent-once"), "").unwrap();
    f.manager.connect(SECOND).await.unwrap_err();
    assert!(!f.root.join("silent-once").exists());

    f.manager.connect(SECOND).await.unwrap();
    let last = spawns(&f.root);
    assert_eq!(went_over(&f.root, last), Some(socket_of(&f, CONNECTION_ID)));
    for id in [CONNECTION_ID, SECOND] {
        f.manager.disconnect(id).await.unwrap();
    }
}

/// The sign-in belongs to the login, whichever workspace it was made for: it stays until the
/// last workspace that uses it is disconnected.
#[tokio::test]
async fn disconnecting_one_workspace_keeps_the_shared_sign_in() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("kept-sign-in", &[], timing).await;
    also_saved(&f, SECOND, |_| ()).await;
    needs_a_sign_in(&f.root);
    let shared = Some(socket_of(&f, CONNECTION_ID));
    for (first, last) in [(CONNECTION_ID, SECOND), (SECOND, CONNECTION_ID)] {
        sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
        let sign_in = signed_in_as(&f, CONNECTION_ID);
        f.manager.connect(SECOND).await.unwrap();

        f.manager.disconnect(first).await.unwrap();
        a_while().await;
        assert!(runs(sign_in), "{last} still goes over it");
        assert!(is_up(&f.manager, last).await);
        // Nor does anybody sign in again for one that drops, or that is connected again.
        let before = spawns(&f.root);
        end_bridge(&f.root, before - usize::from(last == CONNECTION_ID));
        until(async || spawns(&f.root) > before && is_up(&f.manager, last).await).await;
        f.manager.connect(first).await.unwrap();
        for n in before + 1..=spawns(&f.root) {
            assert_eq!(went_over(&f.root, n), shared, "bridge {n}");
        }

        f.manager.disconnect(first).await.unwrap();
        assert!(runs(sign_in));
        f.manager.disconnect(last).await.unwrap();
        until(async || !runs(sign_in)).await;
    }
}

/// A sign-in ends with the network it was made on. The person can make another one.
#[tokio::test]
async fn a_sign_in_can_follow_one_that_ended() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("next-sign-in", &[], timing).await;
    needs_a_sign_in(&f.root);
    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    let first = signed_in_as(&f, CONNECTION_ID);
    unsafe { libc::kill(first, libc::SIGKILL) };
    until(async || !runs(first)).await;
    end_bridge(&f.root, 1);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;
    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    assert!(is_up(&f.manager, CONNECTION_ID).await);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// How many refused sign-ins with nobody there are on record, for each login.
fn refused(f: &Fixture) -> Vec<usize> {
    let saved = f.manager.choices.read();
    saved.logins.values().map(|l| l.refused_at.len()).collect()
}

/// The server refused the key, the fourth time today, and the person then signs in without a
/// question: it takes the key again. What drops next comes back by itself, also after the shared
/// sign-in ended.
#[tokio::test]
async fn a_sign_in_that_asked_nothing_shows_that_the_key_works() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("key-works-again", &[], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    needs_a_sign_in(&f.root);
    end_bridge(&f.root, 1);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;
    until(async || refused(&f) == [1]).await;
    // Two minutes ago, so that the server has had its minute of rest.
    f.manager
        .choices
        .change(|saved| {
            let logins = saved.logins.values_mut();
            logins.for_each(|login| login.refused_at[0] -= 120);
            for server in saved.servers.values_mut() {
                let last = server.refused_at[0] - 120;
                server.refused_at = [3, 2, 1, 0].map(|hours| last - hours * 3600).into();
            }
        })
        .unwrap();

    fs::remove_file(f.root.join("needs-sign-in")).unwrap();
    sign_in_for_others(&f, CONNECTION_ID).await.unwrap();
    until(async || refused(&f).is_empty()).await;
    let shared = signed_in_as(&f, CONNECTION_ID);
    unsafe { libc::kill(shared, libc::SIGKILL) };
    until(async || !runs(shared)).await;
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    until(async || spawns(&f.root) > before && is_up(&f.manager, CONNECTION_ID).await).await;
    assert_eq!(went_over(&f.root, spawns(&f.root)), None);
    let servers = &f.manager.choices.read().servers;
    let counted: Vec<usize> = servers.values().map(|s| s.refused_at.len()).collect();
    assert_eq!(counted, [4], "the server may still count them");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// The person had to answer something, so the key alone is still not enough. The next drop
/// waits for them, and the server is not asked in vain.
#[tokio::test]
async fn a_sign_in_the_person_answered_leaves_what_was_refused() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture("answered-sign-in", &[], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    needs_a_sign_in(&f.root);
    end_bridge(&f.root, 1);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;

    let socket = f.manager.control_path(CONNECTION_ID).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    sign_in_typing(CONNECTION_ID, "123456\r").await.unwrap();
    let shared = signed_in_as(&f, CONNECTION_ID);
    unsafe { libc::kill(shared, libc::SIGKILL) };
    until(async || !runs(shared)).await;
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;
    a_while().await;
    assert_eq!(spawns(&f.root), before);
    assert_eq!(refused(&f), [1]);
}

/// The server refused the key while nobody was there. The person then typed a password in the
/// sign-in window, and the workspace is up over that sign-in.
async fn after_a_typed_sign_in(label: &str) -> Fixture {
    let timing = fast(Duration::from_millis(60));
    let f = sign_in_fixture(label, &[], timing).await;
    f.manager.connect(CONNECTION_ID).await.unwrap();
    needs_a_sign_in(&f.root);
    end_bridge(&f.root, 1);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;
    until(async || refused(&f) == [1]).await;
    let socket = f.manager.control_path(CONNECTION_ID).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    sign_in_typing(CONNECTION_ID, "123456\r").await.unwrap();
    a_while().await;
    assert_eq!(refused(&f), [1], "after the typed sign-in");
    f
}

/// The sign-in is too slow to say that it is there at the next look at it. It is asked twice,
/// once as the workspace's own and once as one on the same login.
async fn at_a_slow_look<T>(f: &Fixture, looks: impl std::future::Future<Output = T>) -> T {
    let silent = f.root.join("silent-once");
    fs::write(&silent, "").unwrap();
    let again = async {
        until(async || !silent.exists()).await;
        fs::write(&silent, "").unwrap();
        until(async || !silent.exists()).await;
    };
    tokio::join!(looks, again).0
}

/// Their next Connect goes over that sign-in though it did not say that it is there. The key
/// alone is still not enough.
#[tokio::test]
async fn a_connect_over_a_slow_sign_in_shows_nothing_about_the_key() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = after_a_typed_sign_in("slow-to-say").await;
    at_a_slow_look(&f, f.manager.connect(CONNECTION_ID))
        .await
        .unwrap();
    a_while().await;
    assert_eq!(refused(&f), [1], "after a Connect over that sign-in");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// Nor does the keeper's own dial over it. The login did not answer once, perhaps because it
/// waits for a phone, and it may ask only once more.
#[tokio::test]
async fn a_dial_over_a_slow_sign_in_shows_nothing_about_the_login() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = after_a_typed_sign_in("slow-dial").await;
    let forget_refusals = |saved: &mut stay_connected::Saved| {
        for login in saved.logins.values_mut() {
            login.refused_at.clear();
            login.silent = 1;
        }
        let servers = saved.servers.values_mut();
        servers.for_each(|server| server.refused_at.clear());
    };
    f.manager.choices.change(forget_refusals).unwrap();
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    at_a_slow_look(&f, async {}).await;
    let is_back = async || spawns(&f.root) > before && is_up(&f.manager, CONNECTION_ID).await;
    until_within(Duration::from_secs(30), "it is back", is_back).await;
    let own = Some(socket_of(&f, CONNECTION_ID));
    assert_eq!(went_over(&f.root, spawns(&f.root)), own);
    a_while().await;
    let saved = f.manager.choices.read();
    let silent: Vec<u32> = saved.logins.values().map(|login| login.silent).collect();
    assert_eq!(silent, [1]);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// What the server refused before does not matter to a sign-in that is there. When it is too
/// slow to say so, Crew asks it again and does not wait for the person.
#[tokio::test]
async fn a_slow_sign_in_is_asked_again_before_the_person_is() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = after_a_typed_sign_in("slow-limits").await;
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    at_a_slow_look(&f, async {}).await;
    let is_back = async || {
        assert_ne!(link_state(&f.manager), LinkState::NeedsYou);
        spawns(&f.root) > before && is_up(&f.manager, CONNECTION_ID).await
    };
    until_within(Duration::from_secs(30), "it is back", is_back).await;
    assert_eq!(spawns(&f.root), before + 1);
    let own = Some(socket_of(&f, CONNECTION_ID));
    assert_eq!(went_over(&f.root, before + 1), own);
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// The same for a sign-in that was made for another workspace.
#[tokio::test]
async fn a_slow_shared_sign_in_is_asked_again_before_the_person_is() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = after_a_typed_sign_in("slow-shared").await;
    also_saved(&f, SECOND, |_| ()).await;
    f.manager.connect(SECOND).await.unwrap();
    let before = spawns(&f.root);
    let shared = Some(socket_of(&f, CONNECTION_ID));
    assert_eq!(went_over(&f.root, before), shared);
    fs::write(f.root.join("silent-once"), "").unwrap();
    end_bridge(&f.root, before);
    let is_back = async || {
        assert_ne!(state_of(&f.manager, SECOND), LinkState::NeedsYou);
        spawns(&f.root) > before && is_up(&f.manager, SECOND).await
    };
    until_within(Duration::from_secs(30), "it is back", is_back).await;
    assert!(!f.root.join("silent-once").exists());
    assert_eq!(spawns(&f.root), before + 1);
    assert_eq!(went_over(&f.root, before + 1), shared);
    for id in [CONNECTION_ID, SECOND] {
        f.manager.disconnect(id).await.unwrap();
    }
}

/// A server lets only so many bridges share a sign-in. The dial after one that was turned away
/// signs in afresh although a sign-in is there: a key that works then has worked, and the limits
/// hold.
#[tokio::test]
async fn a_dial_round_a_live_sign_in_is_a_sign_in_of_its_own() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let f = after_a_typed_sign_in("no-room").await;
    fs::remove_file(f.root.join("needs-sign-in")).unwrap();
    fs::write(f.root.join("no-room"), "").unwrap();
    let logins = f.manager.keeper.get().unwrap().logins_of(CONNECTION_ID);
    let on_record = |refused_at: &[u64], silent: u32| {
        let record = |saved: &mut Saved| {
            saved.servers.clear();
            for login in &logins {
                let login = saved.logins.entry(login.clone()).or_default();
                login.refused_at = refused_at.to_vec();
                login.silent = silent;
            }
        };
        f.manager.choices.change(record).unwrap();
    };

    // The login did not answer once.
    on_record(&[], 1);
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    until(async || spawns(&f.root) > before + 1 && is_up(&f.manager, CONNECTION_ID).await).await;
    assert_eq!(spawns(&f.root), before + 2);
    assert!(runs(signed_in_as(&f, CONNECTION_ID)));
    until(async || {
        let logins = &f.manager.choices.read().logins;
        logins.values().all(|login| login.silent == 0)
    })
    .await;

    // The server refused it a minute ago.
    on_record(&[dial::since_1970().as_secs() - 70], 0);
    let before = spawns(&f.root);
    end_bridge(&f.root, before);
    until(async || link_state(&f.manager) == LinkState::NeedsYou).await;
    a_while().await;
    assert_eq!(spawns(&f.root), before + 1, "only the one over the sign-in");
    f.manager.disconnect(CONNECTION_ID).await.unwrap();
}

/// Reading the device key may make the system ask for a password. So what the service would sign
/// by itself waits until the person has used the workspace here, unless the key is kept where
/// nothing asks.
#[tokio::test]
async fn no_background_step_reads_the_device_key_before_a_person_does() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let timing = fast(Duration::from_millis(60));
    let mut f = fixture("key-at-rest", &["serve"], timing).await;
    let signs = |n: usize| {
        let root = f.root.clone();
        async move || methods_on(&root, n).contains(&"auth.challenge".to_owned())
    };
    let [second, third, fourth, fifth] = [2, 3, 4, 5].map(signs);
    std::env::set_var("BIOROUTER_DISABLE_KEYRING", "false");
    let key = hex(&device_key().to_bytes());
    f.manager
        .write_credential(&format!("device:{CONNECTION_ID}"), &key)
        .unwrap();
    f.manager.connect(CONNECTION_ID).await.unwrap();
    use_it(&f).await;
    until(async || saved_choice(&f).is_some_and(|choice| choice.member)).await;
    // Two things are to be signed: a stop the workspace has not confirmed, and the question
    // after a dial whether the device is still known.
    grant_worker(&f).await;
    f.manager
        .update_registry(|r| {
            let scope = r.scopes.get_mut(WORKER).unwrap();
            scope.expired = true;
            scope.revocation = Some(Revocation::Unconfirmed);
            Ok(())
        })
        .await
        .unwrap();

    f.manager = another_service(&f, timing);
    until(async || status(&f.manager).await.0 == "connected").await;
    a_while().await;
    assert!(!second().await, "{:?}", methods_on(&f.root, 2));
    end_bridge(&f.root, 2);
    until(async || spawns(&f.root) == 3 && status(&f.manager).await.0 == "connected").await;
    a_while().await;
    assert!(!third().await, "{:?}", methods_on(&f.root, 3));

    // The person opens Crew. What waited is done, and the next dial asks its question.
    use_it(&f).await;
    until(async || revokes_of(&f.root, "keepalive-run") == 1).await;
    end_bridge(&f.root, 3);
    until(fourth).await;

    // Nothing asks for a key in a file.
    std::env::set_var("BIOROUTER_DISABLE_KEYRING", "true");
    f.manager = another_service(&f, timing);
    until(fifth).await;
}

/// One thing a person does in Crew.
async fn use_it(f: &Fixture) {
    f.manager
        .human_request(CONNECTION_ID, "workspace.snapshot", json!({}), None)
        .await
        .unwrap();
}
