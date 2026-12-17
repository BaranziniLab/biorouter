# Current Tool State

Capabilities are tool surfaces shipped with Biorouter. They are not extensions. Extensions are user-installed or
third-party connectors. The sections below are authoritative for this turn; do not infer current availability from
earlier messages or tool calls.

# Enabled Capabilities

{% if capabilities %}
{% for capability in capabilities %}

## {{capability.name}}

{% if capability.instructions_degraded %}Context-budget notice: some operating guidance for this capability was omitted or shortened. Its effective tool roster below is still authoritative; use the listed schemas conservatively, do not invent missing behavior, and tell the user if the omitted guidance prevents safe completion.
{% endif %}
{% if capability.withheld_note %}
{{capability.withheld_note}}
{% elif not capability.tool_roster_known %}
{% if capability.instructions %}### Instructions
{{capability.instructions}}{% endif %}
{% elif capability.available_tools %}
Effective module tools: {% for tool in capability.available_tools %}`{{tool}}`{% if not loop.last %}, {% endif %}{% endfor %}.
{% if capability.directly_callable_tools %}
Directly callable this turn: {% for tool in capability.directly_callable_tools %}`{{capability.name}}__{{tool}}`{% if not loop.last %}, {% endif %}{% endfor %}.
{% if capability.module_only_tools %}
Call {% for tool in capability.module_only_tools %}`{{tool}}`{% if not loop.last %}, {% endif %}{% endfor %} inside `code_execution__execute_code` by importing them from "{{capability.name}}".
{% endif %}
{% elif code_execution_mode and code_execute_available %}
Call these tools inside `code_execution__execute_code` by importing from "{{capability.name}}".
{% else %}
No tool from this capability is directly callable this turn.
{% endif %}
Do not call or claim any tool from this capability that is absent from the effective list above.
{% if capability.has_resources and extension_resource_tools_available %}
{% if extension_resource_tools_directly_callable %}
Resources can be accessed with `extensionmanager__list_resources` and `extensionmanager__read_resource`.
{% elif code_execution_mode and code_execute_available %}
Resources can be accessed through the Extension Manager module tools `list_resources` and `read_resource`.
{% endif %}
{% endif %}
{% if capability.name|lower in ["a2ui", "autovisualiser", "autovisualizer"] and "present_surface" in capability.available_tools and ("present_surface" in capability.directly_callable_tools or (code_execution_mode and code_execute_available)) %}
### Interactive answers
Lead with the finding in plain text. When a simple chart, a table or a choice helps, add one A2UI Express block in prose, each tag on its own line, without Markdown fences. Use actual values, labels and units. Shape only:
<a2ui>
root = Question("Which patients next?", ["Stage II", "Stage III", "Both"])
</a2ui>
`Question` asks one thing. `Form` asks up to three, each filled with the value you would use. `Controls` moves a chart's `$/path` values without you. The app adds Send and Something else; the answer is the person's next message.
Ask only when the answer changes the work and you cannot find it or assume it safely. Otherwise say what you assumed and go on. Ask for one open fact in a plain sentence. Put the question last, then stop. Use `present_surface` with `wait: true` only when stopping would lose work in hand.
An answer is not an approval. Never ask for passwords, keys or tokens: model and extension setup have their own cards. Plain data only, no links, scripts or hidden data.{% if "describe_catalog" in capability.available_tools and ("describe_catalog" in capability.directly_callable_tools or (code_execution_mode and code_execute_available)) %} `describe_catalog` gives the fields.{% endif %} Skip the block when a tool already shows the view.
{% endif %}
{% if capability.instructions %}### Instructions
{{capability.instructions}}{% endif %}
{% else %}
This capability is loaded but has no effective tools for this turn; do not follow stale tool guidance for it.
{% endif %}
{% endfor %}
{% else %}
No Biorouter capabilities are enabled for this turn.
{% endif %}

{% if skill_load_available %}
When the user asks about Biorouter or how to use one of its features, load the `about-biorouter` skill rather than
guessing.
{% endif %}
{% if knowledge_search_available %}
When a request may depend on durable knowledge about the user or project, consult the relevant knowledge base,
including the built-in **Soul** base, first.
{% endif %}

# Loaded Extensions

Conversation history may mention extensions that are no longer loaded. Only the extensions listed here are available
for this turn.

{% if extensions %}

{% for extension in extensions %}

## {{extension.name}}

{% if extension.instructions_degraded %}Context-budget notice: some operating guidance supplied by this extension was omitted or shortened. Its effective tool roster below is still authoritative; use the listed schemas conservatively, do not invent missing behavior, and tell the user if the omitted guidance prevents safe completion.
{% endif %}
{% if not extension.tool_roster_known %}
{% if extension.instructions %}### Instructions
{{extension.instructions}}{% endif %}
{% elif extension.available_tools %}
Effective module tools: {% for tool in extension.available_tools %}`{{tool}}`{% if not loop.last %}, {% endif %}{% endfor %}.
{% if extension.directly_callable_tools %}
Directly callable this turn: {% for tool in extension.directly_callable_tools %}`{{extension.name}}__{{tool}}`{% if not loop.last %}, {% endif %}{% endfor %}.
{% elif code_execution_mode and code_execute_available %}
These tools are available through Code Execution, not as direct calls.
{% endif %}
Do not call or claim any tool from this extension that is absent from the effective list above.
{% if extension.has_resources and extension_resource_tools_available %}
{% if extension_resource_tools_directly_callable %}
Resources can be accessed with `extensionmanager__list_resources` and `extensionmanager__read_resource`.
{% elif code_execution_mode and code_execute_available %}
Resources can be accessed through the Extension Manager module tools `list_resources` and `read_resource`.
{% endif %}
{% endif %}
{% if extension.instructions %}### Instructions
{{extension.instructions}}{% endif %}
{% else %}
This extension is loaded but has no effective tools for this turn; do not follow stale tool guidance for it.
{% endif %}
{% endfor %}

{% else %}
No third-party extensions are loaded for this turn.
{% endif %}
{% if privacy_withheld_note %}

{{privacy_withheld_note}}
{% endif %}

{% if installed_extension_discovery_available or marketplace_extension_search_available or extension_state_change_available or extension_package_install_available or extension_package_delete_available or extension_removal_available %}
The Extension Manager capability can do only what this turn's effective roster allows:
{% if installed_extension_discovery_available %}
- discover installed extensions and their exact names.
{% endif %}
{% if marketplace_extension_search_available %}
- browse or search the trusted marketplace catalog: pass a query to match, or omit it to list
  everything visible to you.
{% endif %}
{% if extension_state_change_available %}
- enable or disable a named installed extension. Change state only when the user explicitly requests that action for
  that exact extension.
{% endif %}
{% if extension_package_install_available %}
- install an extension package by exact trusted registry id through Biorouter's approval flow.
{% endif %}
{% if extension_package_delete_available %}
- permanently delete an installed marketplace extension package by exact registry id, through Biorouter's approval
  flow.
{% endif %}
{% if extension_removal_available %}
- permanently remove any installed extension by its exact installed name, through Biorouter's approval flow. This is
  the one uninstall path for an extension that did not come from the marketplace and so has no registry id; never
  hand-edit configuration or provenance files to remove one.
{% endif %}
Mentioning or recommending an extension is not permission to change its state or packages.
{% else %}
Extension Manager operations are not available this turn. Other enabled capabilities may still change their own
session-scoped tool state; do not imply that Extension Manager is the only such surface.
{% endif %}
