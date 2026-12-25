//! Crew stays connected in the background: the service dials what the person wants after it
//! started, tries at once when the desktop app says why, and says how each connection stands.
//!
//! Each test starts the real `biorouterd agent` on a profile of its own, in its real start
//! order, and asks it over HTTP as the desktop app does. One test runs the chat host in this
//! process instead, because a chat's tools have no route.
//!
//! **Offline.** `ssh` and `ssh-keyscan` are this binary, first on the service's `PATH`: a fake
//! server that notes every dial. Proxies point at a closed port, so the service's own fetches at
//! start reach nothing.
#![cfg(unix)]

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root before `main`.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use serde_json::{json, Value};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Set only in a fake tool's process: the folder of the service it plays the servers for.
const FAKE_ROOT: &str = "BIOROUTER_CREW_KEEPS_CONNECTED_FAKE_ROOT";
/// Set only in a fake tool's process: `ssh` or `ssh-keyscan`.
const FAKE_TOOL: &str = "BIOROUTER_CREW_KEEPS_CONNECTED_FAKE_TOOL";
/// The user-action key the desktop app would hold; the service keeps only its digest.
const USER_KEY: &str = "crew-keeps-connected-user-action-key";
const SECRET: &str = "crew-keeps-connected-secret";
const SOCKET: &str = "/tmp/crew-1000-0123456789abcdef0123456789abcdef/broker.sock";
/// The key every fake server gives, as `ssh-keyscan` prints it, and its fingerprint.
const HOST_KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIDVMyBQ3psSwstgc8+Mce5VHIZN5GFuu3xE6WV8pfFkD";
const FINGERPRINT: &str = "SHA256:XA01Ou0eChdPDyZiadGxCZ/g+7RnODImHcZEtuRmV8g";
/// In everything the fake `ssh` says, and in no log.
const CANARY: &str = "canary-words-of-ssh";
/// Longer than any step takes, also on a busy computer.
const LONG: Duration = Duration::from_secs(90);

// ---------------------------------------------------------------------------------------------
// The workspace key, signed with `rustls`' own Ed25519.
// ---------------------------------------------------------------------------------------------

mod workspace_key {
    use rustls::crypto::ring::sign::any_eddsa_type;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use rustls::sign::SigningKey;
    use rustls::SignatureScheme;
    use std::sync::Arc;

    /// PKCS#8 v1 for an Ed25519 private key, before the 32-byte seed.
    const PKCS8_ED25519_PREFIX: [u8; 16] = [
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];

    pub const SEED: [u8; 32] = [9; 32];

    fn key() -> Arc<dyn SigningKey> {
        let mut der = PKCS8_ED25519_PREFIX.to_vec();
        der.extend_from_slice(&SEED);
        any_eddsa_type(&PrivatePkcs8KeyDer::from(der)).expect("an Ed25519 seed")
    }

    pub fn public_hex() -> String {
        let key = key();
        let spki = key.public_key().expect("Ed25519 keys have a public key");
        let spki: &[u8] = spki.as_ref();
        hex::encode(&spki[spki.len() - 32..])
    }

    pub fn sign_hex(message: &[u8]) -> String {
        let signer = key()
            .choose_scheme(&[SignatureScheme::ED25519])
            .expect("an Ed25519 signer");
        hex::encode(signer.sign(message).expect("Ed25519 signs"))
    }
}

// ---------------------------------------------------------------------------------------------
// The fake servers
// ---------------------------------------------------------------------------------------------

/// What a host does with a dial. In `<root>/hosts/<host>`, read again for each.
const WORKS: &str = "works";
const UNREACHABLE: &str = "unreachable";
const HANGS: &str = "hangs";
/// Works once this computer has its host key.
const NEEDS_ITS_KEY_KNOWN: &str = "needs-its-key-known";

mod fake {
    use super::*;
    use std::io::BufRead;

    /// OpenSSH options that take a value.
    const WITH_VALUE: &[&str] = &[
        "-B", "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o",
        "-p", "-Q", "-R", "-S", "-T", "-t", "-W", "-w",
    ];

    /// The destination: the first argument that is neither an option nor an option's value.
    fn target(args: &[String], bare: &[&str]) -> Option<String> {
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if WITH_VALUE.contains(&arg.as_str()) && !bare.contains(&arg.as_str()) {
                rest.next();
            } else if !arg.starts_with('-') {
                return Some(arg.clone());
            }
        }
        None
    }

    fn append(path: &Path, line: &str) {
        if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = log.write_all(format!("{line}\n").as_bytes());
        }
    }

    pub fn run(root: &Path, tool: &str) -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let bare: &[&str] = if tool == "ssh" { &["-T"] } else { &[] };
        let Some(target) = target(&args, bare) else {
            return 255;
        };
        let host = target.rsplit_once('@').map_or(&*target, |(_, host)| host);
        if tool == "ssh-keyscan" {
            println!("{host} ssh-ed25519 {HOST_KEY}");
            return 0;
        }
        if args.iter().any(|arg| arg == "-O") {
            return 255;
        }
        if args.iter().any(|arg| arg == "-G") {
            return settings(root, &args, host);
        }
        dial(root, &args, host)
    }

    /// `-o NAME=value` from the command line.
    fn option(args: &[String], name: &str) -> Option<String> {
        args.windows(2)
            .filter(|pair| pair[0] == "-o")
            .find_map(|pair| pair[1].strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    }

    fn settings(root: &Path, args: &[String], host: &str) -> i32 {
        append(&root.join("asked"), host);
        // A `Match exec` or a name server that takes its time.
        while root.join("settings-hang").exists() {
            std::thread::sleep(Duration::from_millis(50));
        }
        let hostname = match host {
            "my-lab" => "lab.crew.test",
            host => host,
        };
        let known = option(args, "UserKnownHostsFile").unwrap_or_else(|| "none".into());
        println!("hostname {hostname}\nport 22\nuser mallory");
        println!("userknownhostsfile {known}\nglobalknownhostsfile none\nhashknownhosts no");
        println!("stricthostkeychecking yes\nbatchmode yes");
        for line in [
            "forwardagent no",
            "forwardx11 no",
            "permitlocalcommand no",
            "clearallforwardings yes",
            "nohostauthenticationforlocalhost no",
            "tunnel no",
            "forkafterauthentication no",
            "gssapidelegatecredentials no",
            "proxycommand none",
            "proxyjump none",
            "controlmaster no",
            "controlpersist no",
            "controlpath none",
        ] {
            println!("{line}");
        }
        0
    }

    fn dial(root: &Path, args: &[String], host: &str) -> i32 {
        let port = fs::read_to_string(root.join("port")).unwrap_or_default();
        let listening = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).is_ok();
        let note = json!({"host": host, "pid": std::process::id(), "listening": listening});
        append(&root.join("dials"), &note.to_string());
        match fs::read_to_string(root.join("hosts").join(host))
            .unwrap_or_default()
            .as_str()
        {
            WORKS => {}
            NEEDS_ITS_KEY_KNOWN if knows(args, host) => {}
            NEEDS_ITS_KEY_KNOWN => {
                eprintln!("{CANARY}\nNo ED25519 host key is known for {host} and you have requested strict checking.\r\nHost key verification failed.\r");
                return 255;
            }
            HANGS => {
                while root.exists() {
                    std::thread::sleep(Duration::from_millis(100));
                }
                return 255;
            }
            _ => {
                eprintln!("{CANARY}\nssh: connect to host {host} port 22: Connection refused\r");
                return 255;
            }
        }
        eprintln!("{CANARY}\nAuthenticated to {host} ([192.0.2.7]:22) using \"publickey\".\r");
        bridge(host)
    }

    fn knows(args: &[String], host: &str) -> bool {
        let known = option(args, "UserKnownHostsFile").unwrap_or_default();
        fs::read_to_string(known).is_ok_and(|text| text.lines().any(|line| line.starts_with(host)))
    }

    /// Answer the workspace's protocol until the service closes the pipe.
    fn bridge(host: &str) -> i32 {
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let Ok(frame) = serde_json::from_str::<Value>(&line.unwrap_or_default()) else {
                return 1;
            };
            let nonce = frame["params"]["challenge_nonce"].as_str();
            let mut answer = match frame["method"].as_str().unwrap_or_default() {
                "hello" => json!({"result": hello(host, nonce.unwrap_or_default())}),
                _ => json!({"error": {"code": "unsupported", "message": "unsupported"}}),
            };
            answer["id"] = frame["id"].clone();
            if writeln!(out, "{answer}")
                .and_then(|()| out.flush())
                .is_err()
            {
                return 1;
            }
        }
        0
    }

    fn hello(host: &str, nonce: &str) -> Value {
        let (workspace_id, node_id) = (workspace_id(host), node_id(host));
        let key = workspace_key::public_hex();
        let v1 = biorouter_crew::hello_v1_payload(&workspace_id, 1000, nonce, &key, &node_id);
        json!({
            "protocol": 1,
            "workspace_id": workspace_id,
            "host_uid": 1000,
            "mode": "private",
            "institution_id": "ucsf",
            "policy_epoch": 1,
            "name": null,
            "workspace_public_key": key,
            "node_id": node_id,
            "challenge_nonce": nonce,
            "signature": workspace_key::sign_hex(&v1),
            "capabilities": [],
        })
    }
}

fn digest(text: &str) -> String {
    hex::encode(<sha2::Sha256 as sha2::Digest>::digest(text))
}

fn node_id(host: &str) -> String {
    digest(host)
}

fn workspace_id(host: &str) -> String {
    connection_id(&format!("workspace on {host}"))
}

/// A UUID that belongs to `name`.
fn connection_id(name: &str) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(name);
    uuid::Builder::from_random_bytes(digest[..16].try_into().unwrap())
        .into_uuid()
        .to_string()
}

#[ctor::ctor]
fn play_a_fake_tool() {
    if let (Some(root), Ok(tool)) = (std::env::var_os(FAKE_ROOT), std::env::var(FAKE_TOOL)) {
        std::process::exit(fake::run(Path::new(&root), &tool));
    }
}

// ---------------------------------------------------------------------------------------------
// A computer with saved workspaces, and its Biorouter service
// ---------------------------------------------------------------------------------------------

/// A saved, verified connection to the workspace on `host`.
fn saved(host: &str) -> Value {
    json!({
        "id": connection_id(host),
        "node_id": node_id(host),
        "name": "Rosalind's workspace",
        "ssh_target": format!("mallory@{host}"),
        "port": null,
        "identity_file": null,
        "proxy_jump": null,
        "socket_path": SOCKET,
        "owner_uid": 1000,
        "workspace_id": workspace_id(host),
        "workspace_public_key": workspace_key::public_hex(),
        "cluster_connection_id": connection_id(&format!("cluster of {host}")),
        "mode": "private",
        "institution_id": "ucsf",
        "policy_epoch": 1,
        "status": "disconnected",
        "last_error": null,
        "device_id": hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            hex::decode(workspace_key::public_hex()).unwrap(),
        )),
        "public_key": workspace_key::public_hex(),
    })
}

/// Put `hosts` in the Crew settings under the profile `root`: each with whether the person wants
/// it, the first connected last. Their device keys, in files, are the servers' own.
fn save(root: &Path, hosts: &[(&str, bool)]) {
    let crew = root.join("config/crew");
    let keys = crew.join("credentials");
    fs::create_dir_all(&keys).unwrap();
    for (host, _) in hosts {
        let key = digest(&format!("device:{}", connection_id(host)));
        fs::write(keys.join(key), hex::encode(workspace_key::SEED)).unwrap();
    }
    let connections: Vec<Value> = hosts.iter().map(|(host, _)| saved(host)).collect();
    let registry = json!({"connections": connections, "scopes": {}});
    fs::write(crew.join("connections.json"), registry.to_string()).unwrap();
    let choices: serde_json::Map<String, Value> = hosts
        .iter()
        .enumerate()
        .map(|(at, (host, wanted))| {
            let choice = json!({"wanted": wanted, "member": true, "up_at": 1_000 - at});
            (connection_id(host), choice)
        })
        .collect();
    let choices = json!({"version": 1, "connections": choices});
    fs::write(crew.join("stay-connected.json"), choices.to_string()).unwrap();
}

/// A folder of fake tools whose servers read `root`.
fn fake_tools(root: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(root.join("hosts")).unwrap();
    fs::create_dir_all(root.join("profile/home/.ssh")).unwrap();
    let this = std::env::current_exe().unwrap();
    let (root, this) = (root.display(), this.display());
    assert!(!format!("{root}{this}").contains('\''));
    for tool in ["ssh", "ssh-keyscan"] {
        let script =
            format!("#!/bin/sh\n{FAKE_ROOT}='{root}' {FAKE_TOOL}='{tool}' exec '{this}' \"$@\"\n");
        test_sandbox::write_executable(&bin.join(tool), script, 0o700).unwrap();
    }
    bin
}

/// How the service was started.
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// By the desktop app or `biorouter crew`: with the person's key.
    Desktop,
    /// By hand, or by a launcher that lost its key.
    Keyless,
    /// By `biorouter serve`, for a browser.
    Served,
}

/// A folder for one service and its servers.
fn folder() -> tempfile::TempDir {
    let folder = tempfile::Builder::new().prefix("crew-kc-").tempdir();
    folder.unwrap()
}

struct Service {
    root: tempfile::TempDir,
    port: u16,
    child: Child,
    http: reqwest::blocking::Client,
}

impl Service {
    fn start(hosts: &[(&str, bool)], does: &str) -> Self {
        Self::start_as(As::Desktop, hosts, does)
    }

    /// Start the service with `hosts` saved, each doing `does`, and wait until it answers.
    fn start_as(how: As, hosts: &[(&str, bool)], does: &str) -> Self {
        Self::start_in(folder(), how, hosts, does)
    }

    /// [`Self::start_as`] in `root`, from [`folder`].
    fn start_in(root: tempfile::TempDir, how: As, hosts: &[(&str, bool)], does: &str) -> Self {
        save(root.path(), hosts);
        let bin = fake_tools(root.path());
        for (host, _) in hosts {
            fs::write(root.path().join("hosts").join(host), does).unwrap();
        }
        fs::write(
            root.path().join("profile/home/.ssh/config"),
            "Host my-lab\n  HostName lab.crew.test\n",
        )
        .unwrap();
        fs::create_dir_all(root.path().join("web")).unwrap();
        fs::write(root.path().join("web/index.html"), "<head></head>").unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        fs::write(root.path().join("port"), port.to_string()).unwrap();

        let nowhere = "http://127.0.0.1:9";
        let mut command = Command::new(env!("CARGO_BIN_EXE_biorouterd"));
        command
            .arg("agent")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", root.path().join("profile/home"))
            .env("BIOROUTER_PATH_ROOT", root.path())
            .env("BIOROUTER_DEV_PROFILE_ROOT", root.path().join("profile"))
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("BIOROUTER_HOST", "127.0.0.1")
            .env("BIOROUTER_PORT", port.to_string())
            .env("BIOROUTER_SERVER__SECRET_KEY", SECRET)
            .env("HTTPS_PROXY", nowhere)
            .env("HTTP_PROXY", nowhere)
            .env("ALL_PROXY", nowhere)
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("SSH_AUTH_SOCK")
            .env_remove(biorouter::daemon_runtime::SHARED_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(root.path().join("stderr")).unwrap());
        if how == As::Served {
            command.env("BIOROUTER_SERVE_UI", root.path().join("web"));
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if how != As::Keyless {
            writeln!(stdin, "{}", digest(USER_KEY)).unwrap();
        }
        drop(stdin);
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(LONG)
            .build()
            .unwrap();
        let service = Self {
            root,
            port,
            child,
            http,
        };
        service.until("the service answers", || {
            let status = service.http.get(service.url("/status")).send();
            status.is_ok_and(|answer| answer.status().is_success())
        });
        service
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Wait for `done`, or fail with what the service wrote.
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + LONG;
        while !done() {
            assert!(
                Instant::now() < deadline,
                "never: {what}\ndials: {:?}\n{}",
                self.dials(),
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn send(&self, request: reqwest::blocking::RequestBuilder) -> (u16, Value) {
        let answer = request.header("X-Secret-Key", SECRET).send().unwrap();
        let status = answer.status().as_u16();
        let text = answer.text().unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    fn get(&self, path: &str) -> Value {
        let request = self.http.get(self.url(path));
        let (status, body) = self.send(request.header("X-User-Action", USER_KEY));
        assert_eq!(status, 200, "{body}");
        body
    }

    fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let request = self.http.post(self.url(path)).json(body);
        self.send(request.header("X-User-Action", USER_KEY))
    }

    /// The saved connection to `host`, as a list shows it.
    fn listed(&self, host: &str) -> Value {
        let list = self.get("/crew/connections");
        let connections = list["connections"].as_array().unwrap();
        let id = connection_id(host);
        let found = connections.iter().find(|saved| saved["id"] == *id);
        found.unwrap_or_else(|| panic!("{host}: {list}")).clone()
    }

    fn state(&self, host: &str) -> String {
        let listed = self.listed(host);
        listed["link"]["state"].as_str().unwrap_or("none").into()
    }

    fn does(&self, host: &str, does: &str) {
        fs::write(self.root.path().join("hosts").join(host), does).unwrap();
    }

    /// Every dial so far, oldest first.
    fn dials(&self) -> Vec<Value> {
        fs::read_to_string(self.root.path().join("dials"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn dialled(&self, host: &str) -> usize {
        let dials = self.dials();
        dials.iter().filter(|dial| dial["host"] == *host).count()
    }

    /// The `ssh` that carries the last dial to `host`.
    fn bridge(&self, host: &str) -> u32 {
        let dials = self.dials();
        let last = dials.iter().rev().find(|dial| dial["host"] == *host);
        last.unwrap()["pid"].as_u64().unwrap() as u32
    }

    /// What the service wrote to its log.
    fn log(&self) -> String {
        fn read(dir: &Path, into: &mut String) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read(&path, into);
                } else if path.extension().is_some_and(|kind| kind == "log") {
                    into.push_str(&fs::read_to_string(path).unwrap_or_default());
                }
            }
        }
        let mut log = String::new();
        read(&self.root.path().join("state"), &mut log);
        log
    }

    /// Ask the service to end, as a quit does, and wait until it has.
    fn stop(&mut self) {
        signal(self.child.id(), "TERM");
        let deadline = Instant::now() + LONG;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the service did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Signal a program this test started, by its process id.
fn signal(pid: u32, name: &str) -> bool {
    let kill = Command::new("/bin/kill")
        .args([&format!("-{name}"), &pid.to_string()])
        .stderr(Stdio::null())
        .status();
    kill.unwrap().success()
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[test]
fn the_service_dials_wanted_workspaces_after_it_listens() {
    let hosts = [
        ("lab.crew.test", true),
        ("attic.crew.test", false),
        ("barn.crew.test", true),
    ];
    let service = Service::start(&hosts, WORKS);
    service.until("both are connected", || {
        service.state("lab.crew.test") == "connected"
            && service.state("barn.crew.test") == "connected"
    });
    let dials = service.dials();
    let mut dialled: Vec<&str> = dials.iter().map(|d| d["host"].as_str().unwrap()).collect();
    dialled.sort_unstable();
    assert_eq!(dialled, ["barn.crew.test", "lab.crew.test"]);
    assert!(dials.iter().all(|dial| dial["listening"] == true));
    let off = service.listed("attic.crew.test");
    assert_eq!(off["link"]["state"], "off", "{off}");
    assert_eq!(off["status"], "disconnected");
    let up = service.listed("lab.crew.test");
    assert_eq!(up["status"], "connected");
    assert_eq!(up["link"]["reason"], Value::Null);
    assert_eq!(up["link"]["next_try"], Value::Null);
    assert_eq!(up["link"]["background_reads"], true);
    assert!(up["link"]["since"].as_u64().unwrap() > 1_766_400_000);
}

/// `biorouter serve` stays as it was, and with no key nobody could disconnect again.
#[test]
fn a_served_or_keyless_service_dials_nobody() {
    let hosts = [("lab.crew.test", true)];
    let services = std::thread::scope(|scope| {
        [As::Served, As::Keyless, As::Desktop]
            .map(|how| scope.spawn(move || Service::start_as(how, &hosts, WORKS)))
            .map(|started| started.join().unwrap())
    });
    let [served, keyless, desktop] = &services;
    // Longer than the one that does dial took, and then some.
    desktop.until("the desktop's service dials", || {
        !desktop.dials().is_empty()
    });
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(served.dials(), Vec::<Value>::new());
    assert_eq!(keyless.dials(), Vec::<Value>::new());
    assert_eq!(served.state("lab.crew.test"), "off");
}

#[test]
fn a_stopped_service_leaves_no_dial_behind() {
    let mut service = Service::start(&[("lab.crew.test", true)], HANGS);
    service.until("the dial hangs", || service.dialled("lab.crew.test") == 1);
    let ssh = service.bridge("lab.crew.test");
    assert!(signal(ssh, "0"), "it runs");
    service.stop();
    service.until("its ssh ends with it", || !signal(ssh, "0"));
}

#[test]
fn try_now_needs_proof_and_dials() {
    let hosts = [("lab.crew.test", true), ("attic.crew.test", false)];
    // Nothing but a new network, or the person, brings this one forward.
    let service = Service::start(&hosts, NEEDS_ITS_KEY_KNOWN);
    service.until("the first try waits for the person", || {
        service.state("lab.crew.test") == "needs_you"
    });
    let link = service.listed("lab.crew.test")["link"].clone();
    assert_eq!(link["reason"], "host_key_unknown", "{link}");
    let dialled = service.dialled("lab.crew.test");

    let without = service.http.post(service.url("/crew/try-now"));
    let (status, body) = service.send(without.json(&json!({"why": "network"})));
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "crew_user_action_required");
    let (status, body) = service.post("/crew/try-now", &json!({"why": "later"}));
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["code"], "crew_request_invalid");
    let (status, body) = service.post("/crew/try-now", &json!({"why": "woke"}));
    assert_eq!(status, 204, "{body}");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(service.dialled("lab.crew.test"), dialled);

    let choices = service.root.path().join("config/crew/stay-connected.json");
    let wanted = |host: &str| {
        let saved: Value = serde_json::from_slice(&fs::read(&choices).unwrap()).unwrap();
        saved["connections"][connection_id(host)]["wanted"].clone()
    };
    let (status, body) = service.post("/crew/try-now", &json!({"why": "network"}));
    assert_eq!(status, 204, "{body}");
    service.until("it is tried at once", || {
        service.dialled("lab.crew.test") == dialled + 1
    });
    assert_eq!(service.dialled("attic.crew.test"), 0);
    assert_eq!(
        (wanted("lab.crew.test"), wanted("attic.crew.test")),
        (json!(true), json!(false))
    );
    // Every focus sends one, so no window may read its lists again for it.
    let since = service.get("/crew/changes")["revision"].clone();
    assert_eq!(service.post("/crew/try-now", &json!({"why": "app"})).0, 204);
    let changes = service.get(&format!("/crew/changes?since={since}&timeout_ms=1500"));
    let kinds = changes["changes"].as_array().unwrap();
    assert!(
        kinds.iter().all(|change| change["kind"] == "link"),
        "{changes}"
    );
}

/// `biorouter crew connections remove` looks at a connection this way.
#[test]
fn a_look_needs_proof_and_is_no_connect() {
    let service = Service::start(&[("lab.crew.test", false)], WORKS);
    let id = connection_id("lab.crew.test");
    let connect = format!("/crew/connections/{id}/connect");

    let look = format!("{connect}?look=true");
    let (status, body) = service.send(service.http.post(service.url(&look)));
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "crew_user_action_required");
    let (status, body) = service.post(&format!("{connect}?peek=true"), &json!({}));
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "crew_request_invalid");
    assert_eq!(service.dialled("lab.crew.test"), 0);

    let (status, body) = service.post(&look, &json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "connected", "{body}");
    service.until("it ends by itself", || {
        service.state("lab.crew.test") == "off"
    });
    assert_eq!(service.dialled("lab.crew.test"), 1);
    let saved = service.root.path().join("config/crew/stay-connected.json");
    let saved: Value = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
    assert_eq!(saved["connections"][&id]["wanted"], false, "{saved}");
}

#[test]
fn a_trusted_host_key_wakes_the_workspace() {
    let service = Service::start(&[("lab.crew.test", true)], NEEDS_ITS_KEY_KNOWN);
    service.until("its key is unknown", || {
        service.dialled("lab.crew.test") == 1
    });
    service.until("it waits for the person", || {
        service.listed("lab.crew.test")["last_error_code"] == "crew_ssh_host_key_unknown"
    });
    let trust = json!({"host": "lab.crew.test", "port": 22, "login": "mallory@lab.crew.test",
        "fingerprint": FINGERPRINT});
    let (status, body) = service.post("/crew/host-keys/trust", &trust);
    assert_eq!(status, 200, "{body}");
    service.until("it connects by itself", || {
        service.listed("lab.crew.test")["status"] == "connected"
    });
    assert_eq!(service.dialled("lab.crew.test"), 2);
}

#[test]
fn a_list_never_waits_for_the_ssh_config() {
    let root = folder();
    let hang = root.path().join("settings-hang");
    fs::write(&hang, "").unwrap();
    // Nor does the start of the service.
    let service = Service::start_in(root, As::Desktop, &[("lab.crew.test", false)], WORKS);
    let began = Instant::now();
    for _ in 0..3 {
        // No name is known yet, so the server is called by its address.
        assert_eq!(
            service.listed("lab.crew.test")["server_label"],
            "lab.crew.test"
        );
    }
    let took = began.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");

    let since = service.get("/crew/changes")["revision"].clone();
    fs::remove_file(&hang).unwrap();
    // A look at the names that was given up is made again at once when they change.
    let config = service.root.path().join("profile/home/.ssh/config");
    let names = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{names}# mine\n")).unwrap();
    service.until("the person's own name for it", || {
        service.listed("lab.crew.test")["server_label"] == "my-lab"
    });
    let changes = service.get(&format!("/crew/changes?since={since}&timeout_ms=0"));
    let kinds = changes["changes"].as_array().unwrap();
    assert!(
        kinds.iter().any(|change| change["kind"] == "server_name"),
        "{changes}"
    );
}

/// Before anyone asks for a list, which answers with the address while a name is looked up.
/// Nothing else asks `ssh` about a workspace that is off. A busy computer may give a look up, so
/// this holds that there was one; the test above holds what it finds.
#[test]
fn the_start_of_the_service_looks_up_each_servers_name() {
    let service = Service::start(&[("lab.crew.test", false)], WORKS);
    let asked = service.root.path().join("asked");
    service.until("its name is looked up", || {
        fs::read_to_string(&asked).is_ok_and(|asked| asked.contains("lab.crew.test"))
    });
}

#[test]
fn a_background_change_reaches_the_change_feed() {
    let service = Service::start(&[("lab.crew.test", true)], WORKS);
    let connected = || service.listed("lab.crew.test")["status"] == "connected";
    service.until("it is connected", connected);
    let mut since = service.get("/crew/changes")["revision"].clone();
    // The person's own window would show it anyway; nobody asked for this one.
    service.does("lab.crew.test", UNREACHABLE);
    assert!(signal(service.bridge("lab.crew.test"), "KILL"));
    let mut seen = Vec::new();
    let deadline = Instant::now() + LONG;
    while !seen.contains(&"reconnecting".to_owned()) || seen.last().unwrap() != "connected" {
        assert!(Instant::now() < deadline, "{seen:?}\n{}", service.log());
        let delta = service.get(&format!("/crew/changes?since={since}&timeout_ms=20000"));
        since = delta["revision"].clone();
        for change in delta["changes"].as_array().unwrap() {
            if change["kind"] == "link" {
                assert_eq!(change["connection_id"], connection_id("lab.crew.test"));
                seen.push(service.state("lab.crew.test"));
                service.does("lab.crew.test", WORKS);
            }
        }
    }
}

#[test]
fn link_log_lines_hold_no_name_or_address() {
    let service = Service::start(&[("lab.crew.test", true)], UNREACHABLE);
    service.until("the first try fails", || {
        service.listed("lab.crew.test")["last_error_code"] == "crew_ssh_unreachable"
    });
    service.does("lab.crew.test", WORKS);
    let id = connection_id("lab.crew.test");
    let ups = || {
        let up = format!("crew link: connection={id} from=reconnecting to=connected ");
        service.log().matches(&up).count()
    };
    service.until("it is connected", || ups() == 1);
    assert!(signal(service.bridge("lab.crew.test"), "KILL"));
    service.until("it is connected again", || ups() == 2);

    let mut log = service.log();
    assert!(
        log.contains("crew keeper: started wanted=1 off=0 ended=0"),
        "{log}"
    );
    log.push_str(&fs::read_to_string(service.root.path().join("stderr")).unwrap());
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("crew link:"))
        .collect();
    for words in [
        "from=off to=reconnecting reason=none by=start",
        "to=connected reason=network by=timer tries=2 took_ms=",
        "from=connected to=reconnecting reason=bridge_ended by=",
        "to=connected reason=bridge_ended by=",
    ] {
        assert!(
            lines.iter().any(|line| line.contains(words)),
            "{words}\n{lines:#?}"
        );
    }
    for secret in ["crew.test", "mallory", "Rosalind", "192.0.2.7", CANARY] {
        let told: Vec<&str> = log.lines().filter(|line| line.contains(secret)).collect();
        assert!(told.is_empty(), "{secret}: {told:#?}");
    }
}

/// While a workspace comes back by itself, a chat is told so and not to connect it, which would
/// ask the person on a card.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_gets_no_connect_card_while_reconnecting() {
    use biorouter::crew::tool_host::{self, PersonTool, PersonToolCall};
    use biorouter::pending_user_action::PendingUserActions;
    use biorouter::session::session_manager::SessionType;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    // This process's own profile, which only this test uses.
    let root = PathBuf::from(std::env::var_os("BIOROUTER_PATH_ROOT").unwrap());
    save(&root, &[("lab.crew.test", true)]);
    let bin = fake_tools(&root);
    std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    std::env::set_var("BIOROUTER_DEV_PROFILE_ROOT", root.join("profile"));
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    let state = biorouter_server::state::AppState::new().await.unwrap();
    biorouter_server::routes::crew_tools::install(state.clone());
    let sessions = state.session_manager();
    let chat = sessions.create_session(root.clone(), "A chat".into(), SessionType::User);
    let chat = chat.await.unwrap().id;

    // What a chat reads about the workspace's members, with the person there to allow it.
    let read = || async {
        let call = PersonToolCall {
            tool: PersonTool::Read,
            action: "members".into(),
            params: json!({"connection": connection_id("lab.crew.test")}),
            session_id: chat.clone(),
            tool_call_id: Some(uuid::Uuid::new_v4().to_string()),
            capability: biorouter::privacy::CallCapability::public_enforced(),
            cancel: CancellationToken::new(),
            approvals: Arc::clone(PendingUserActions::global()),
        };
        let host = tool_host::get().unwrap();
        host.call(call).await.unwrap_err().to_string()
    };
    let refused = read().await;
    assert!(refused.contains("crew_not_connected"), "{refused}");
    assert!(refused.contains("action connect"), "{refused}");

    let stop = CancellationToken::new();
    let keeper = biorouter::crew::keep_connected(stop.clone());
    let deadline = Instant::now() + LONG;
    let refused = loop {
        let refused = read().await;
        if refused.contains("crew_reconnecting") {
            break refused;
        }
        assert!(Instant::now() < deadline, "{refused}");
    };
    assert!(!refused.contains("action connect"), "{refused}");
    // The first try fails, and nothing changes for the chat.
    while !fs::exists(root.join("dials")).unwrap() {
        assert!(Instant::now() < deadline, "it was never dialled");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let refused = read().await;
    assert!(refused.contains("crew_reconnecting"), "{refused}");
    assert!(!refused.contains("action connect"), "{refused}");
    let cards = PendingUserActions::global().pending_cards_for_session(&chat);
    assert!(cards.is_empty(), "{cards:?}");
    stop.cancel();
    keeper.await.unwrap();
}
