# Connector tool output

The model-facing envelope for account connectors identifies the tool and source
in each text block's opening tag. When the connector has an author label or has
identified an outside sender, it includes those details in the tag. The text
between the tags is untrusted tool data.

Dispatch supplies the source and author separately from the MCP response.
Use short display labels that are safe to share with the selected model.
The author label must come from the connector's vetted display label, never
from message content such as a sender name a message carries. These labels
describe where a field came from. Permission checks and sender verification
belong to the connector and its dispatch path.

For account connectors, `BIOROUTER_TOOL_OUTPUT_GUARDRAIL=off` disables the
optional scans. The envelope still applies to plain text, embedded text, and
transport error messages. Keep the raw response for protocol consumers and
renderers that require it.

When integrating a connector, apply the envelope to the model-facing response
after the error classifier reads the original error. Supply field metadata in
the order of the response's content blocks, counting binary blocks as well.
Keep model-bound structured fields within the same trust boundary when creating
their text representation.
