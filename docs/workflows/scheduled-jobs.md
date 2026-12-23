# Scheduled jobs

> **What this is.** A guide to Biorouter's built-in cron scheduler: how to register a workflow to run unattended, the cron syntax it accepts, and what a workflow must contain to survive running headless.
> **Status:** Current.
> **Audience:** end users running recurring analysis or reporting jobs.

Biorouter includes a built-in scheduler that lets you run workflows on a schedule — automatically, without manual intervention. This is useful for recurring analysis jobs, nightly data processing, periodic report generation, or any task you want to run at regular intervals. Everything the scheduler runs is a workflow file, so read [the workflows index](README.md) first if you have not written one yet.

## What the scheduler does

The scheduler lets you:

- Schedule any workflow to run at a specified time or on a recurring cron schedule
- Run Biorouter in headless (non-interactive) mode as a background job
- Persist scheduled jobs across sessions
- Manage (list, pause, delete) scheduled jobs through the Desktop UI or CLI

Scheduled jobs are stored in `schedule.json` in Biorouter's data directory, so they survive application restarts. Every Biorouter process on the machine shares that file. See [One schedule, several processes](#one-schedule-several-processes).

## Creating a scheduled job

### From the Desktop UI

1. Open the sidebar.
2. Open **Scheduler**.
3. Click **New schedule**.
4. Name the schedule and choose the workflow file you want to run.
5. Choose how often it runs with the time picker ("Every day at 2:00 PM").
6. Click **Create schedule**.

To schedule a workflow from the Workflows page instead, open the workflow's `⋯` menu and choose **Schedule…**.

### From the CLI

Use the `schedule` command or ask Biorouter directly in a session:

```sh
# Start a session and instruct Biorouter to schedule a workflow
biorouter session

# In the session:
> Schedule the "nightly-analysis" workflow to run every day at 2am
```

Biorouter asks you to approve the job before creating it, then confirms the cron expression.

> **Note.** `biorouter schedule add` registers a job from a terminal. Its flags and a worked example are in [Creating and sharing workflows](creating-and-sharing-workflows.md#schedule-a-workflow) and the [`schedule` command reference](../cli/command-reference.md#schedule). It is not a way to skip being asked: when it has to write the schedule file itself it asks for confirmation at the terminal, and refuses when there is nobody there to ask.

### When the agent schedules something, you approve it

A scheduled job is a standing agent run. Once it exists, a new session starts on its schedule with nobody watching and does whatever its workflow says. So the agent cannot set one up, or change one, without you. Every change the `platform__manage_schedule` tool can make raises an approval card first:

| Action | What the card asks |
|---|---|
| `create` | Run this workflow automatically on this schedule. |
| `run_now` | Run this schedule once, right now, outside its schedule. |
| `pause` / `unpause` | Stop this schedule running, or start it running again. |
| `delete` | Remove this schedule for good. |
| `kill` | Stop the run that is in progress now. |

The card says in words when the job runs (for example *every day at 02:00, this computer's local time*), which workflow it runs, and how: in the background, on the chat's model, under your permission mode. The card for `create` also shows the whole workflow, not just its path, because the workflow is what the unattended run will do. The exact cron expression is always on the card as well. A schedule written in a shape the card cannot put into words is quoted rather than paraphrased.

- **The card appears in every permission mode**, Autonomous included. The tool parks the card itself, so the permission mode does not decide whether you are asked. The card for saving a workflow with `platform__manage_workflow` works the same way.
- **Only you can approve it.** The card needs proof that a person clicked it, so an agent cannot approve its own schedule.
- **Reading asks nothing.** `list`, `inspect`, `sessions` and `session_content` change nothing and raise no card.
- **A chat that is not on a private model is not told about private schedules.** `list` leaves them out and always ends by saying that such schedules are not listed. `inspect` answers as if the schedule did not exist. The agent can still ask to run, pause, resume, stop or delete one by its ID. You approve that on a card as usual, but the chat is not told what came of it. The Scheduler page shows it.
- **Impossible changes are refused without a card.** For example: a schedule that does not exist, stopping a run that is not running, a cron expression the scheduler cannot parse, or a workflow that hides characters the card could not show.
- **In a browser session started by `biorouter serve`**, nobody can approve anything, so the tool offers only the read actions. Make changes in the desktop app or with the `biorouter` command line instead.
- **The command line is not a way round the card.** An agent with a shell can run `biorouter schedule add` (and `remove`, and `run-now`), and until 2026-09 that wrote a standing agent run with nobody asked. Those three now need a person whenever the command has to change the schedule file itself: a confirmation at an interactive terminal, and a refusal — exit 2, nothing written — when there is no terminal to ask at, which is the case in every agent's shell. The confirmation says when the job will run in the same words the card uses. A script without a terminal is not locked out: give it `BIOROUTER_SERVER__SECRET_KEY` and a running daemon and the change goes through that daemon, which is the operator's own key and is deliberately never passed to a tool.

## Cron expression format

Scheduled jobs use standard cron syntax:

```text
┌─────── minute (0–59)
│ ┌───── hour (0–23)
│ │ ┌─── day of month (1–31)
│ │ │ ┌─ month (1–12)
│ │ │ │ ┌ day of week (0–7, 0 and 7 = Sunday)
│ │ │ │ │
* * * * *
```

Common examples:

| Expression | Meaning |
|---|---|
| `0 2 * * *` | Every day at 2:00 AM |
| `0 9 * * 1` | Every Monday at 9:00 AM |
| `0 */6 * * *` | Every 6 hours |
| `*/30 * * * *` | Every 30 minutes |
| `0 0 1 * *` | First day of every month at midnight |

## Managing scheduled jobs

### From the Desktop UI

The Scheduler page shows all active and paused jobs. Each row has:
- A status dot and the status in words: Running, Paused, Failed or Scheduled
- The schedule in words (the cron expression is in its tooltip) and when it last ran
- On a failed job, the reason it failed
- Actions on hover: Pause or Resume (Stop while a run is in progress) and a `⋯` menu with Edit, Run now, Inspect run and Delete… (it asks you to confirm)

### From the CLI

```sh
# List all scheduled jobs
biorouter schedule list

# Delete a scheduled job by ID
biorouter schedule remove --schedule-id <job-id>
```

### One schedule, several processes

Whichever process runs a schedule keeps it in memory, but all of them share `schedule.json`. So a job added in a terminal, by a terminal session's `/schedule`, or by a second Biorouter is still one schedule:

- **A running Biorouter follows the file.** It checks the file every couple of seconds. It picks up jobs other processes added or removed, and jobs they paused or re-timed, within 60 seconds at most. It checks again before every run, so it does not run a job that was deleted or paused elsewhere. Before this, a job added from a terminal while the app was running was missing from the Scheduler page and from the agent's list, could not be deleted from either, and never ran until the app restarted.
- **`biorouter schedule` asks the running daemon first.** When this terminal can reach a daemon (`BIOROUTER_SERVER__SECRET_KEY` and `BIOROUTER_PORT` in its environment), `add`, `remove`, `list` and `run-now` go to that daemon, and the change is live at once. When it cannot, the command writes the file itself and says when a running Biorouter will pick up the change. A terminal next to the desktop app can never reach the app's own daemon, which uses a random port and secret, so it takes the second path, and the app picks the job up from the file. See the [`schedule` command reference](../cli/command-reference.md#schedule).
- **A row the app cannot schedule** is not listed. Usually this is a row whose workflow file has been deleted. You can still remove it by ID.

## Headless (non-interactive) mode

Scheduled jobs always run in headless mode — Biorouter executes the workflow without any user interaction. For this to work correctly, your workflow must:

1. Include a `prompt` field (not just `instructions`) — the `prompt` is the initial message sent automatically.
2. Not depend on user input during execution (no `user_prompt` parameters that need interactive input at runtime).
3. Pre-fill all required parameters, either in the workflow's `parameters` defaults or in the schedule configuration.

**Example workflow suitable for scheduling:**
```yaml
version: "1.0.0"
title: "Nightly Gene Expression Report"
description: "Runs a differential expression analysis and saves results"
instructions: "You are a bioinformatics assistant. Generate a concise summary report."
prompt: "Run the differential expression pipeline on today's data and save the results to /reports/{{ today }}/summary.md"
settings:
  biorouter_provider: "anthropic"
  biorouter_model: "claude-sonnet-4-20250514"
```

## Which model a run uses

A schedule made in a chat runs on that chat's model. When the chat is deleted, or records no model, its runs use your default model instead. A schedule that no chat made (one added on the Scheduler or Workflows page, or with `biorouter schedule`) always uses your default model, also when that model is public and its earlier runs were private. The rest of this section is about schedules made in a chat.

**A schedule that belongs to private work does not move to a public model on its own.** A schedule made in a chat belongs to private work when any of these is true:

- The chat that made it is private.
- That chat is gone, and while it was there you resumed or saved the schedule on the Scheduler page, approved a resume on a card, or a private chat made or resumed it. After the chat is gone, resuming or saving a public schedule does not make it private while your default model is public, unless the provider ships as private (see below).
- One of its earlier runs is a private chat. A run's chat also becomes private when you continue it on a private model.

If the model a run would use is public, the run does not start and nothing is sent. The Scheduler page shows the reason on the job, and a schedule with a limited number of runs does not lose one.

To let it run on a public model from then on, open the **Scheduler** page in the desktop app, **Pause** the job and then **Resume** it. The reason then goes from the job. Saving it with **Edit** counts too, where the dialog can show the job's schedule. It cannot show some, such as every 2 hours.

This decides it only while the job shows that reason. Before that, nothing is decided, and the next run is refused first.

A job can also be refused because its model is private and nobody chose that model for it. Pausing and resuming it then lets it run on that private model, and decides nothing about a public one. If the job belongs to private work and its next run would use a public model, that run is refused with the reason above, and you pause and resume it once more. That happens in two cases:

- You have since made a public model your default. A public schedule simply runs.
- The provider ships as private and is set to a public model, such as an Ollama cloud model. The first reason goes by the provider's name. Here a public schedule whose chat is gone takes the second step too, because Biorouter can no longer tell what that chat was.

Only you can decide this, so three things do not:

- **Run now** is refused for the same reason.
- `/schedule resume`, and resuming from an approval card in a chat, start the timer again but the runs are still refused.
- A page opened with `biorouter serve` cannot do it, because the server cannot check that the request is yours.

On a computer without the desktop app, first copy the workflow file the schedule uses, because removing a schedule deletes the copy Biorouter keeps. Then remove the schedule and add it again from your copy with [`biorouter schedule`](#from-the-cli). A schedule added that way belongs to no chat, so it runs on your default model.

If you resumed or saved a public schedule, approved a resume on a card, or a private chat resumed it, and the chat that made it is deleted later, its runs on a public model are refused in the same way, because Biorouter can no longer tell what that chat was. The way out is the same.

## Environment and credentials

Scheduled jobs run in the same environment as the Biorouter server process. Make sure:

- API keys for the required LLM provider are available in the environment or keyring.
- Any extensions the workflow uses are installed and configured.
- File paths referenced in the workflow are accessible at the time the job runs.

## Output and logging

- Runs that create a chat save their output in session history. Review them in the desktop
  session list or with `biorouter sessions`.
- The schedule records a failed attempt even if readiness fails before a chat is created.
  Correct the problem, then choose **Run now** or wait for the next scheduled time.
- A workflow that declares monitors or a phase plan (`decision_settings` or
  `orchestration_plan`, see [Supervision](workflow-schema-reference.md#supervision-decision_settings-and-orchestration_plan))
  has them applied to the run's new chat before it starts. When they cannot be applied, for
  example a decision model the chat may not use, a phase plan while Biorouter is not in the
  Autonomous approval mode, or a top-level `monitors:` key that belongs under
  `decision_settings`, the run leaves no chat, and the schedule's last error reads "The workflow
  was not started: " and the reason, such as "The workflow was not started: `monitors` is not a
  top-level workflow field: monitors go under `decision_settings.monitors`." The firing is still
  counted, like any other setup failure. A scheduled workflow file is read exactly as the CLI and
  the app read it, so a file that would fail there fails here too.
- A failed Meditation run keeps its last successful discovery date. The next run searches
  from that date; it starts a new chat rather than resuming the failed one.

## Example workflows worth scheduling

Each block below is a **workflow file**, not a schedule. Save it, then register it with the scheduler using the Desktop or CLI steps above; the cron expression lives on the schedule, not in the file. Each one includes a `prompt`, as headless mode requires.

**Recurring research workflows:**
```yaml
# daily-literature-scan.yaml
title: "Daily Literature Scan"
description: "Fetches and summarizes new PubMed papers on a topic"
prompt: "Search PubMed for papers published today about CRISPR gene therapy. Summarize the top 5 results."
extensions:
  - type: stdio
    name: fetch
    cmd: uvx
    args: [mcp-server-fetch]
    timeout: 60
```

**Automated data reports** — no extensions or settings, so it runs against your configured defaults:
```yaml
# weekly-cohort-stats.yaml
title: "Weekly Cohort Statistics"
description: "Computes summary statistics for the study cohort"
prompt: "Generate a weekly statistics report from the cohort database and save to /reports/week-{{ week_number }}.md"
```

**Pipeline monitoring** — adds a `retry` block so a failed run is re-attempted before the next scheduled slot:
```yaml
# pipeline-health-check.yaml
title: "Pipeline Health Check"
description: "Checks status of all running analysis pipelines"
prompt: "Check the status of all jobs in the analysis queue and summarize any failures or delays."
retry:
  max_retries: 2
  checks:
    - type: shell
      command: "test -f /tmp/health-check-complete"
```

## Related documentation

- [Workflows](README.md) — the file format everything the scheduler runs is written in.
- [Creating and sharing workflows](creating-and-sharing-workflows.md#schedule-a-workflow) — the Desktop Scheduler view and the `biorouter schedule add` CLI path in detail.
- [Workflow schema reference](workflow-schema-reference.md#retry) — the full `retry` and `response` schemas the examples above use.
- [biorouter CLI command reference](../cli/command-reference.md#schedule) — every `schedule` subcommand and flag.
- [Headless Linux deployment](../deployment/headless-linux.md) — running Biorouter on a server where scheduled jobs have no GUI to fall back on.
