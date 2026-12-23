//! Ordinary work that must not ask, beside the work that must still ask.
//!
//! Every fixture here is a POSIX command line, for the reason given above the
//! parent module.

use super::*;

/// Long enough that a file written after it has a later creation time than one
/// written before it, on every file system the suite runs on.
fn pause() {
    std::thread::sleep(Duration::from_millis(60));
}

/// A project folder with work from before the chat, and the moment the chat began.
struct Project {
    /// Removes the files when the test is done.
    _tree: Scratch,
    root: PathBuf,
    started: SystemTime,
}

impl Project {
    fn new() -> Self {
        let tree = Scratch::new();
        tree.populated("scratch", 3);
        Self::begun(tree, "")
    }

    /// A chat that begins now, in the folder `root` of the tree.
    fn begun(tree: Scratch, root: &str) -> Self {
        pause();
        // A chat's start is kept in whole seconds.
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 1;
        let started = UNIX_EPOCH + Duration::from_secs(started);
        while SystemTime::now() < started {
            pause();
        }
        Self {
            root: tree.path().join(root),
            _tree: tree,
            started,
        }
    }

    fn write(&self, name: &str) {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "new").unwrap();
    }

    fn asks(&self, command: &str) {
        let session = CallSession::new(&self.root, self.started, &[], &[]);
        let found = shell_findings(command, &session);
        assert!(!found.is_empty(), "`{command}` must ask");
    }

    /// The calls of one step, put to the inspector the way the chat does.
    async fn inspected(&self, id: &str, requests: &[ToolRequest]) -> Vec<String> {
        let started = self.started.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let session = crate::session::Session {
            id: id.to_string(),
            ..session_at(
                &self.root,
                chrono::DateTime::from_timestamp(started, 0).unwrap(),
            )
        };
        SensitiveOpsInspector::unbound()
            .inspect(requests, &[], BioRouterMode::Auto, &session)
            .await
            .unwrap()
            .into_iter()
            .map(|result| format!("{:?}", result.action))
            .collect()
    }
}

// --- a delete by pattern ----------------------------------------------------
//
// A pattern is judged by the folder it reads, not by the files it matches. The
// names a shell will match cannot be known for certain before it runs: the
// folder may be another one by then, and a program may have renamed the files.

/// The command that reads the pattern does so in another folder than the one it
/// starts in. Nothing in the starting folder matches, which says nothing.
#[tokio::test]
async fn a_pattern_read_in_another_folder_asks() {
    let tree = Scratch::new();
    let outside = tree.populated("elsewhere/other", 2);
    for name in ["out/tables/t_old.txt", "sub/t_old.txt", "scratch/fig_1.png"] {
        let path = tree.path().join("proj").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "old").unwrap();
    }
    std::fs::write(tree.path().join("proj/notes.md"), "old").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, tree.path().join("proj/lnk")).unwrap();
    let project = Project::begun(tree, "proj");
    for command in [
        "( cd out/tables && rm -rf t_* )",
        "{ cd out/tables && rm -rf t_*; }",
        "for d in out/*/; do cd \"$d\"; rm -rf t_*; cd - >/dev/null; done",
        "cd scratch && ls && cd - && rm -rf fig_*",
        "pushd sub; ls; popd; rm -rf t_*.txt",
        "bash -c 'cd sub && ls'; rm -rf t_*.txt",
        "rm -rf lnk/../o*",
        "true && { cd ../elsewhere && rm -rf o*; }",
        "eval \"cd ../elsewhere\"; rm -rf oth*",
        "source ./goto.sh && rm -rf oth*",
        "case 1 in 1) cd ../elsewhere; rm -rf oth*;; esac",
        "x=cd; $x ../elsewhere && rm -rf oth*",
    ] {
        let id = format!("pattern-folder-{}", Uuid::new_v4().simple());
        assert!(project
            .inspected(&id, &[shell_request("a", "ls")])
            .await
            .is_empty());
        let cards = project.inspected(&id, &[shell_request("b", command)]).await;
        assert!(!cards.is_empty(), "`{command}` must ask");
    }
}

/// The person's older file has a name the pattern matches only once an earlier
/// call of the same step, or an earlier program of the same command, has run.
#[tokio::test]
async fn a_pattern_beside_something_that_renames_asks() {
    let tree = Scratch::new();
    for name in ["results/fig1.csv", "a.txt", "data.csv"] {
        let path = tree.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "old").unwrap();
    }
    let project = Project::begun(tree, "");
    let call = |name: &str, arguments: Value| {
        let mut request = shell_request("a", "");
        if let Ok(call) = &mut request.tool_call {
            call.name = name.to_string().into();
            call.arguments = Some(args(arguments));
        }
        request
    };
    let moved = "mv results/fig1.csv results/tmp_fig1.csv";
    for first in [
        shell_request("a", moved),
        call(
            "filesystem__move_file",
            json!({ "source": "results/fig1.csv", "destination": "results/tmp_fig1.csv" }),
        ),
        call(
            "code_execution__execute_code",
            json!({ "code": format!("import {{ shell }} from 'developer';\nshell({{ command: '{moved}' }});") }),
        ),
    ] {
        let id = format!("pattern-batch-{}", Uuid::new_v4().simple());
        assert!(project
            .inspected(&id, &[shell_request("a", "ls")])
            .await
            .is_empty());
        let step = [first, shell_request("b", "rm -rf results/tmp_*")];
        let cards = project.inspected(&id, &step).await;
        assert!(!cards.is_empty(), "{:?}", step[0].tool_call);
    }
    for command in [
        "python3 tidy.py && rm -rf results/tmp_*",
        "python3 -c \"from pathlib import Path; Path('a.txt').replace('t_a.txt')\"; rm -rf t_*",
        "python3 -c \"import os; os.renames('a.txt','t_a.txt')\"; rm -rf t_*",
        "python3 -c \"import os; os.symlink('/srv/data','t_l')\"; rm -rf t_*/*",
        "gzip data.csv && rm -rf *.gz",
        "zip -qm t_a.zip a.txt; rm -rf t_*",
        "link a.txt t_a.txt; unlink a.txt; rm -rf t_*",
    ] {
        let id = format!("pattern-program-{}", Uuid::new_v4().simple());
        assert!(project
            .inspected(&id, &[shell_request("a", "ls")])
            .await
            .is_empty());
        let cards = project.inspected(&id, &[shell_request("b", command)]).await;
        assert!(!cards.is_empty(), "`{command}` must ask");
    }
}

/// A file that appeared while the chat ran may be the person's own, so its age
/// does not say whose it is.
#[tokio::test]
async fn a_pattern_over_files_the_person_made_meanwhile_asks() {
    let project = Project::new();
    let id = format!("pattern-person-{}", Uuid::new_v4().simple());
    assert!(project
        .inspected(&id, &[shell_request("a", "ls")])
        .await
        .is_empty());
    for name in ["userdata_1.csv", "analysis_v2/model.R"] {
        project.write(name);
    }
    for command in ["rm -rf userdata*", "rm -rf analysis_v*"] {
        let cards = project.inspected(&id, &[shell_request("b", command)]).await;
        assert!(!cards.is_empty(), "`{command}` must ask");
    }
}

/// The card says what is known, the folder the pattern reads, and never names
/// one file as if it were all.
#[tokio::test]
async fn a_card_for_a_pattern_names_the_folder_and_no_file() {
    let tree = Scratch::new();
    for name in ["A2.txt", "a1.txt", "sub/old/x.txt", "sub/y.txt"] {
        let path = tree.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "old").unwrap();
    }
    let project = Project::begun(tree, "");
    for command in ["rm -rf */", "rm -rf sub/*/", "rm -rf a*", "rm -rf a\\*"] {
        let id = format!("pattern-card-{}", Uuid::new_v4().simple());
        assert!(project
            .inspected(&id, &[shell_request("a", "ls")])
            .await
            .is_empty());
        let cards = project.inspected(&id, &[shell_request("b", command)]).await;
        assert!(!cards.is_empty(), "`{command}` must ask");
        for name in ["A2.txt", "a1.txt", "y.txt", "a file", "a folder"] {
            assert!(!cards[0].contains(name), "`{command}`: {}", cards[0]);
        }
    }
}

/// A brace list is no pattern: it names files, whether they are there or not.
#[tokio::test]
async fn a_brace_range_is_not_read_as_a_pattern() {
    let tree = Scratch::new();
    std::fs::write(tree.path().join("results_2025.csv"), "old").unwrap();
    let project = Project::begun(tree, "");
    let id = format!("pattern-braces-{}", Uuid::new_v4().simple());
    let cards = project
        .inspected(&id, &[shell_request("a", "rm -rf results_{1..3}.csv")])
        .await;
    assert!(cards.is_empty(), "{cards:?}");
}

/// In a project inside a personal folder every pattern asks, with no word about
/// what it matches: the folder may be another one, and the files the person's.
#[test]
fn a_pattern_in_a_project_on_the_desktop_asks() {
    let tree = Scratch::new();
    let home = tree.dir("home");
    let work = home.join("Desktop/proj");
    for name in ["Desktop/proj/sub/a.txt", "Documents/thesis/chap1.md"] {
        let path = home.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "old").unwrap();
    }
    let project = Project::begun(tree, "");
    for name in ["mine_1.csv", "thesis_notes.md"] {
        std::fs::write(work.join(name), "the person's").unwrap();
    }
    let env = EnvFacts::for_platform(
        Platform::host(),
        &work.to_string_lossy(),
        &home.to_string_lossy(),
    );
    for command in [
        "rm -f mine_*.csv",
        "rm thesis*.md",
        "z data; rm -f coh*",
        "cd - && rm -f coh*",
        "cd sub && ls && cd - && rm t_*",
        "true && { cd ~/Documents/thesis && rm -rf chap*; }",
        "eval \"cd ~/Documents/thesis\"; rm -rf chap*",
        "source ~/goto.sh && rm -rf chap*",
        "case 1 in 1) cd ~/Documents/thesis; rm -rf chap*;; esac",
        "x=cd; $x ~/Documents/thesis && rm -rf chap*",
    ] {
        let session = CallSession::new(&work, project.started, &[], &[]);
        let found = sensitive_operations_with_env(
            "developer__shell",
            &args(json!({ "command": command })),
            &session,
            &env,
        );
        assert!(!found.is_empty(), "`{command}` must ask");
    }
}

// --- the lines of a here-document --------------------------------------------

/// R code that a command writes to a file. A name before `<-` is not a command there.
#[test]
fn r_code_in_a_here_document_does_not_ask() {
    let env = nix_env();
    let session = test_session();
    for command in [
        "cat > report/analysis.R <<'EOF'\nmd <- dcast(d, a ~ b)\nrm(list = ls())\nEOF",
        "cat > analysis.R <<'EOF'\nrd <- ~ a + b\nmove <- function(x) x / 2\nEOF\nRscript analysis.R",
        "cat <<-'EOF' > a.R\n\tmd <- dcast(d, a ~ b)\n\tEOF",
    ] {
        let found = sensitive_operations_with_env(
            "developer__shell",
            &args(json!({ "command": command })),
            &session,
            &env,
        );
        assert!(found.is_empty(), "{command}\n{}", found.describe());
    }
}

/// The lines are read as commands, whatever the command does with them. So a line
/// of prose or code that has the shape of a write to a system file asks too.
#[test]
fn the_lines_of_a_here_document_are_judged() {
    let env = nix_env();
    let session = test_session();
    for command in [
        "bash <<'EOF'\necho x > /etc/hosts\nEOF",
        "cat <<'EOF' | sh\necho x > /etc/hosts\nEOF",
        "ssh host <<'EOF'\necho x > /etc/hosts\nEOF",
        "./runner <<'EOF'\necho x > /etc/hosts\nEOF",
        "cat > run.sh <<'EOF'\necho x > /etc/hosts\nEOF",
        "cat > .git/hooks/pre-commit <<'EOF'\necho x > /etc/hosts\nEOF\ngit commit -m a",
        "awk '{system($0)}' <<'EOF'\necho x > /etc/hosts\nEOF",
        "cat > a.txt <<EOF\n$(echo x > /etc/hosts)\nEOF",
        "cat <<'EOF' > notes.md\n> /usr/lib was not touched\nEOF",
        "sqlite3 a.db <<SQL\ndelete from t where b > /etc/x;\nSQL",
    ] {
        let found = sensitive_operations_with_env(
            "developer__shell",
            &args(json!({ "command": command })),
            &session,
            &env,
        );
        assert!(!found.is_empty(), "must ask: {command}");
    }
    let project = Project::new();
    for command in [
        "python3 -c 'import os,sys; os.system(sys.stdin.read())' <<'EOF'\nrm -rf scratch\nEOF",
        "cat > Taskfile.yml <<'EOF'\nclean: |\n  rm -rf scratch\nEOF\ntask clean",
        "sqlite3 a.db <<'EOF'\n.once | rm -rf scratch\nEOF",
    ] {
        project.asks(command);
    }
}

/// `md`, `rd`, `move` and the like are commands to PowerShell on macOS and Linux too,
/// which may be the person's shell or be handed the lines of a here-document.
#[test]
fn a_windows_command_asks_on_every_system() {
    let asks = |command: &str, env: &EnvFacts| {
        assert!(
            super::command_writes_sensitively(command, env).is_some(),
            "{command}"
        );
    };
    for word in WINDOWS_WORDS {
        for command in [
            format!("{word} /etc/hosts"),
            format!("{word} a /etc/hosts"),
            format!("{word} a <- /etc/hosts"),
            format!("pwsh <<'EOF'\n{word} ~/.ssh/config\nEOF"),
            format!("pwsh -c - <<EOF\n{word} /etc/hosts\nEOF"),
            format!("pwsh -c '{word} ~/.ssh/config'"),
            format!("cmd <<'EOF'\n{word} /etc/hosts\nEOF"),
            format!("wine cmd <<'EOF'\n{word} /etc/hosts\nEOF"),
        ] {
            asks(&command, &nix_env());
        }
    }
    for command in [
        "cat > Dockerfile <<'EOF'\nFROM r-base\nCOPY run.sh /usr/local/bin/run.sh\nEOF",
        "mv <- /etc/hosts",
        "cp <- c(a, b) / 2",
    ] {
        asks(command, &nix_env());
    }
    let windows = EnvFacts::for_platform(Platform::Windows, r"C:\Users\me\proj", r"C:\Users\me");
    for command in [
        r"md C:\Windows\System32\x",
        r"copy a C:\Windows\System32\x",
        r"cmd /c rd C:\Windows\System32\x",
        r"md <- C:\Windows\System32\x",
    ] {
        asks(command, &windows);
    }
}

const WINDOWS_WORDS: [&str; 9] = [
    "md", "rd", "copy", "move", "del", "erase", "ren", "xcopy", "robocopy",
];

/// A name, an arrow or `=`, and a value the way R writes one.
const R_VALUES: [&str; 8] = [
    "dcast(d, a ~ b)",
    "reshape2::dcast(d, a ~ b,",
    "function(x) x / 2",
    "function (x) x / 2",
    "merge(a, \"/etc/hosts\") / 2",
    "~ a + b",
    "total / 2",
    "d %>% dcast(a ~ b)",
];

#[test]
fn a_line_of_r_does_not_ask() {
    for word in WINDOWS_WORDS {
        for arrow in ["<-", "<<-", "="] {
            for value in R_VALUES {
                for command in [
                    format!("{word} {arrow} {value}"),
                    format!("x <- 1\n\t{word}  {arrow}  {value}"),
                ] {
                    assert_eq!(
                        super::command_writes_sensitively(&command, &nix_env()),
                        None,
                        "{command}"
                    );
                }
            }
        }
    }
}

/// The same lines ask where PowerShell or cmd is named, by the command or as the
/// person's shell.
#[test]
fn a_line_of_r_asks_beside_a_windows_shell() {
    let mut in_pwsh = nix_env();
    in_pwsh
        .vars
        .insert("SHELL".into(), "/usr/local/bin/pwsh".into());
    for word in WINDOWS_WORDS {
        for arrow in ["<-", "<<-", "="] {
            let line = format!("{word} {arrow} dcast(d, a ~ b)");
            assert!(
                super::command_writes_sensitively(&line, &in_pwsh).is_some(),
                "{line}"
            );
            for host in [
                "pwsh",
                "PowerShell.exe -",
                "cmd",
                "cmd.exe",
                "SHELL=pwsh ./x",
            ] {
                let command = format!("{host} <<'EOF'\n{line}\nEOF");
                assert!(
                    super::command_writes_sensitively(&command, &nix_env()).is_some(),
                    "{command}"
                );
            }
        }
    }
}

/// What follows the arrow must be R. A path or a second word is an argument to a shell.
#[test]
fn a_windows_command_with_an_arrow_or_an_equals_sign_asks() {
    let mut passed = Vec::new();
    for word in WINDOWS_WORDS {
        for rest in [
            "<- /etc/hosts",
            "<- \"/etc/hosts\"",
            "'<-' /etc/hosts",
            "\"<-\" /etc/hosts",
            "\\<- /etc/hosts",
            "<- a /etc/hosts",
            "<- f(x) /etc/hosts",
            "<- f(x) \"/etc/hosts\"",
            "<- f(x, /etc/hosts)",
            "<- f(x) $HOME/.ssh/config",
            "<- f($(echo /etc/hosts))",
            "<- `echo /etc/hosts`",
            "<- f(x, \"a) /etc/hosts",
            "<- a /",
            "<- ~",
            "= /etc/hosts",
            "= ~/.ssh/config",
            "= f(x) /etc/hosts",
            "= a ~/.ssh/config",
        ] {
            let command = format!("{word} {rest}");
            if super::command_writes_sensitively(&command, &nix_env()).is_none() {
                passed.push(command);
            }
        }
    }
    assert!(passed.is_empty(), "{passed:#?}");
    // Only the name is taken back, and nothing else on the line.
    for command in [
        "md <- dcast(d, a ~ b); del /etc/hosts",
        "md <- dcast(d, a ~ b) > /etc/hosts",
        "md <- dcast(d, a ~ b)\ndel /etc/hosts",
    ] {
        assert!(
            super::command_writes_sensitively(command, &nix_env()).is_some(),
            "{command}"
        );
    }
}

// --- the text of a script ----------------------------------------------------

/// The text of a script is judged before any of it runs, so a no stops all of it.
/// A line of R that the script only writes to a file is not a command there either.
#[test]
fn a_script_is_judged_by_its_text_before_it_runs() {
    let env = nix_env();
    let session = test_session();
    let found = |tool: &str, code: &str| {
        sensitive_operations_with_env(tool, &args(json!({ "code": code })), &session, &env)
    };
    let writes_r = "import { text_editor } from 'developer';\n\
                    const cell = `md <- dcast(d, a ~ b)\nrm(x)`;\n\
                    text_editor({ command: 'write', path: 'a.R', file_text: cell });";
    for tool in ["code_execution__execute_code", "sandbox__execute_code"] {
        let asked = found(tool, "shell({ command: 'echo x > /etc/hosts' });");
        assert!(!asked.is_empty(), "{tool}");
        let ordinary = found(tool, writes_r);
        assert!(ordinary.is_empty(), "{tool}: {}", ordinary.describe());
    }
}
