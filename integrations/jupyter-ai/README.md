# Biorouter for Jupyter AI

This package adds **Biorouter** to the chats in Jupyter AI. When you write to
`@Biorouter`, it starts `biorouter acp` and runs the Biorouter agent you have
already set up: the same model, extensions, skills, workflows, knowledge bases
and permissions as in the desktop app or the terminal.

Biorouter keeps its own settings and its own record of each chat. Jupyter AI
draws the chat, shows approval cards and offers its notebook tools to Biorouter.

## Requirements

- **Python 3.10 to 3.12** for the JupyterLab environment.
- **JupyterLab 4.5.9** and **Jupyter AI 3.0.1**. JupyterLab 4.6 does not work
  with this version of Jupyter AI.
- **jupyter-ai-acp-client 0.1.5**, exactly. This package works around faults in
  that version, so it is pinned.
- The **`biorouter` command** on `PATH`, or `BIOROUTER_EXECUTABLE` set to its
  full path.
- A **provider and model** set up in Biorouter.

## Install

Make an environment with a supported Python and install everything into it:

```bash
# from the root of the Biorouter repository
uv venv ~/biorouter-jupyter/.venv --python 3.12
uv pip install --python ~/biorouter-jupyter/.venv/bin/python \
  "jupyterlab==4.5.9" \
  "jupyter-ai==3.0.1" \
  "jupyter-ai-acp-client==0.1.5" \
  "jupyter-ai-persona-manager>=0.0.11,<0.1.0" \
  -e integrations/jupyter-ai
```

With `pip`, activate the environment and run `pip install -e integrations/jupyter-ai`.

## Run

```bash
~/biorouter-jupyter/.venv/bin/jupyter-lab
```

To use a certain `biorouter`, name it:

```bash
BIOROUTER_EXECUTABLE=/full/path/to/biorouter ~/biorouter-jupyter/.venv/bin/jupyter-lab
```

Open a chat, type `@`, choose **Biorouter** and ask.

## How a chat behaves

- **Folder.** Biorouter works in the folder that holds the `.chat` file. The
  notebook tools start at JupyterLab's root folder. Biorouter is told both, and
  is told to use full paths with the notebook tools.
- **A message during a reply waits.** The running reply stays visible, and your
  message runs after it. To end the running reply first, press Stop. If a card
  is waiting for approval, answer it or press Stop.
- **One process.** All chats in one JupyterLab share one `biorouter acp`
  process. If it stops, every chat with a running reply says so, and your next
  message starts it again. The chat's record then says that the earlier request
  was cut off, so your new message is read as a request of its own. Steps of the
  earlier request may have run, and after a crash a command may still be
  running. Check before you ask again. When you shut down JupyterLab (File, Shut
  Down, or Ctrl-C in its terminal) on macOS or Linux, Biorouter ends its commands
  first. Closing
  the browser tab does not stop anything.
- **Attachments.** Biorouter gets the file you attach, not the cells or lines you
  selected in it. Name those in your message.
- **Reopened chats.** Biorouter opens the chat's earlier session. If it cannot,
  the chat says so and goes on in a new session.

## Choose the extensions

By default a chat can use every extension that is turned on in Biorouter. To
allow only some of them, add a line to `jupyter_server_config.py`, in the folder
that `jupyter --config-dir` prints, and restart JupyterLab:

```python
c.BioRouterSettings.only_extensions = ["developer", "spoke"]
```

The list can only take extensions away. It does not turn on one that is off in
Biorouter. An empty list allows none. Jupyter's notebook tools are separate and
stay available. A list needs Biorouter 1.96.1 or later.

## What JupyterLab saves

JupyterLab saves each chat in its `.chat` file as plain text. That includes your
messages, the replies, the names of the tools that ran, and **the full text of
every approval card**, for example a command, a database query or the contents
of a file. The file stays after you close the chat.

Treat a `.chat` file like the data it was used with. To keep chats out of git:

```bash
echo '*.chat' >> .gitignore
git rm --cached path/to/a.chat   # only for a chat that git already tracks
```

This does not remove a chat from commits that were already made. Biorouter also
keeps its own record of each session, so deleting the `.chat` file does not
delete that record.

## The notebook server on port 3001

Jupyter AI installs `jupyter_server_mcp`, which gives agents the notebook tools.
It starts with JupyterLab and listens on port 3001 of this computer.

**It has no password.** JupyterLab's own token does not protect it. Any program
or account on the same computer can use it to read, change and run the notebooks
that JupyterLab can open. It does not accept connections from other computers.

On a computer you share, turn it off. Biorouter then works on notebooks as files
and cannot see what is open in JupyterLab. In `jupyter_server_config.py`:

```python
c.ServerApp.jpserver_extensions = {"jupyter_server_mcp": False}
c.PersonaManager.builtin_mcp_servers = []
```

To use another port, for example when two JupyterLabs run at the same time:

```python
c.MCPExtensionApp.mcp_port = 3002
```

## Run notebooks safely

JupyterLab keeps its own copy of each notebook you open, even after you close the
tab. If the notebook is paired with a text file through Jupytext, JupyterLab does
not notice a run made outside it, for example with
`jupyter nbconvert --execute --inplace`. It can then save its older copy over the
new results.

- **Open notebook:** run it in JupyterLab, yourself or through the notebook
  tools.
- **Run without JupyterLab:** write the result to a different file. For a
  notebook paired with `analysis.py`:

  ```bash
  jupytext --to ipynb --execute --output analysis-run.ipynb analysis.py
  ```

- **Already run in place:** update the time of the paired text file, for example
  with `touch analysis.py`, so that JupyterLab reads the new results. Then open
  the notebook and check that the outputs are there before you commit it.
- **Do not delete or replace the file of an open notebook.** The notebook tools
  can then stop answering. Press Stop and reload the JupyterLab page.

Biorouter gets the same advice in each chat. It is advice to a model, so check
the outputs before you rely on them.

## Verify

Check that Jupyter AI can find the package:

```bash
python -c "from importlib.metadata import entry_points; \
  print([e.value for e in entry_points(group='jupyter_ai.personas') if e.name=='biorouter-acp'])"
# -> ['jupyter_ai_biorouter.persona:BioRouterAcpPersona']
```

Run the package's tests. They use a small stand-in for Biorouter and need no
model:

```bash
python -m unittest discover -s integrations/jupyter-ai/tests
```

## Troubleshooting

- **`@Biorouter` is missing.** Install the package into the same environment as
  JupyterLab, then restart JupyterLab. If the chat shows an error that names
  `only_extensions`, correct that line in `jupyter_server_config.py`.
- **"This persona requires the `biorouter` CLI on PATH".** Install Biorouter or
  set `BIOROUTER_EXECUTABLE`, then restart JupyterLab.
- **"Biorouter could not start".** The chat shows Biorouter's error when it gave
  one. The terminal that runs JupyterLab shows all of its output.
- **"Biorouter has no extension named ...".** A name in `only_extensions` is
  wrong. The error lists the names that Biorouter has. Correct the line in
  `jupyter_server_config.py` and restart JupyterLab.
- **"unexpected argument '--only-extensions'".** This Biorouter is older than
  1.96.1 and does not know the setting. Update Biorouter.
- **No reply, or a provider error.** Run `biorouter` in a terminal and check that
  it answers there.
- **A notebook tool does not answer.** Press Stop and reload the JupyterLab page.
