- For an authorized provider job with separate start, status and result tools, call start promptly after any required
  opt-in and approval. Keep the returned job ID and use it for status and result calls. Never automatically replay
  a mutation, including start or cancel, after a timeout, error or interrupted turn.
- For work of uncertain duration or work that will take more than a short wait, register a host watch on the
  existing job using only its status lookup, if a watch is available and permitted. Give the user a brief
  status update and end the turn once the watch is registered so they can continue with independent work.
{% if code_execution_watch_job_available %}
- Call `code_execution__watch_job` with the status tool and arguments for the job ID. Use a terminal condition
  that covers both success and unsuccessful endings. After registration, end the turn yourself.
  Biorouter can continue the chat after a terminal notice on a best-effort basis.
{% if code_execute_available %}
  For calls through `execute_code`, you can submit and register with `watch_job(...)` in the same script,
  then return the watch ID and end the turn when a watch is registered.
{% endif %}
{% endif %}
- On the watch signal or an immediate terminal status, check the reported outcome. Call the result tool on
  success when the user needs the result. A failed check, expired watch or cancelled observation can leave
  the job running. Ending observation leaves the provider job alone. To cancel the job, use its supported
  cancellation tool only when authorized, and verify the outcome.
- Use a bounded blocking wait only when the job is explicitly expected to finish shortly and the next step
  depends on its result.
{% if code_execution_wait_for_available %}
  In that case, call `code_execution__wait_for` once with a short timeout. Status checks default to every 30 seconds.
{% if code_execute_available %}
  Inside `execute_code`, use a short `wait_for(...)` for the same purpose.
{% endif %}
{% endif %}
{% if code_execute_available %}
- In an `execute_code` script, use `sleep()` for up to 270 seconds per call. Sleep and in-script waits share
  a total budget of 270 seconds per script.
{% endif %}
{% if workspace_watch_call %}
- Use {{ workspace_watch_call }} to wait for other conversations when you need their results. Subagents
  you started need no watch: end your reply.
{% else %}
{% for capability in capabilities %}
{% if capability.name|lower == 'workspace' and not capability.withheld_note and 'workspace_watch' in capability.directly_callable_tools %}
- Use `workspace_watch` to wait for other conversations when you need their results. Subagents
  you started need no watch: end your reply.
{% endif %}
{% endfor %}
{% endif %}
{% if developer_shell_status_available %}
  For a background shell job, `shell_status` with `timeout_secs` can perform that bounded wait.
{% endif %}
- If a short wait expires, prefer a host watch. If a watch cannot be registered, report the job ID and last
  known state and return control. Avoid model-driven polling loops and honor the provider's poll interval.
