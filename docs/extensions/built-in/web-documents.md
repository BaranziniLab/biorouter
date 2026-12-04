# Web & Documents capability

Web & Documents (`webdocuments`) supplies five built-in tools independently of the native desktop runtime:

| Tool | Purpose |
| --- | --- |
| `web_scrape` | Fetch a known HTTP(S) URL, return content, and cache the response. |
| `xlsx_tool` | Read and update Excel workbooks. |
| `docx_tool` | Extract, create, and update Word documents. |
| `pdf_tool` | Extract PDF text and images. |
| `cache` | List, view, delete, and clear cached files. |

Enable it in Settings → Chat → Capabilities or `biorouter configure`. Use the advertised schemas and existing file/privacy permissions. Fetching a known URL does not require desktop control or Biorouter Copilot approval. Document and cache mutations retain their ordinary approval rules.

The tools now use `webdocuments__` names (or the `webdocuments` JavaScript module). The former `computercontroller__` names do not forward. [Biorouter Copilot](computer-controller.md) handles native application interaction and screenshots; [Developer](developer.md) handles code and ordinary files.

## How the document tools reach a file

This release brokers document **reads** only. The document tools read a file through Biorouter's [folder access](../../security/folder-access.md#document-tools), and write as they did before.

| Tool | Reads, through folder access | Writes, unchanged |
| --- | --- | --- |
| `docx_tool` | `extract_text` | `update_doc` |
| `pdf_tool` | `extract_text`, and the PDF `extract_images` opens | `extract_images` (saves into Biorouter's own cache) |
| `xlsx_tool` | `list_worksheets`, `get_columns`, `get_range`, `find_text`, `get_cell` | `update_cell`, `save` |

- **A read** of a file in the chat's working folder needs no folder approval. A file in another folder needs the person's approval on the folder card first, and a route with nobody to ask gets `authorization_required`. The server reads only through a token the app attaches for that one call and that one file, and refuses a read without it, so no route reaches a document around folder access. The secret guard and the machine-wide memory store's refusal still apply. `extract_images` opens its PDF the same way, so a PDF outside the working folder needs the same approval, and a refused one is neither read nor turned into images.
- **A write** uses the path the call names, as before. Biorouter's permission check asks for approval before a document write runs, even when the tool is set to always allow, and with nobody to ask the write is not run. The check runs on a chat's own calls in every permission mode that runs tools (Chat mode runs none), on a Code Execution script the chat runs, and on a coding agent's calls through its bridge. A subagent's write ask goes first to the agent that started it, which answers with its own check in its own mode; that check holds no approval for a document write even under always allow, so no agent decides the ask and it goes on to a person. The check refuses an operation Biorouter does not know, a missing one or one of the wrong type, and where a call's risk is graded every operation that is not a read grades as a write. A read's approval never authorizes a write.
- **One route has no permission check.** `POST /agent/call_tool` runs a call for whoever holds the daemon's secret key, so a document write sent there to run at once, or made by a Code Execution script sent there that way, runs with no approval card. A call sent there to run in the background is judged first by the check a Code Execution script's calls pass, and its document write is refused, because nobody can approve it there. Bringing writes under folder access needs a held write route, which this release does not add. A read sent there, image extraction's included, still passes folder access, and with nobody to ask a file outside the working folder is refused.
- **Images from a PDF** are saved under Biorouter's cache in `pdf_images`. The cache folder and that folder are opened without following a link (on Windows, a link or a junction) planted at either name, and an image's file name keeps only the letters, digits, `-` and `_` of the name the PDF gives it, so nothing is written outside the cache. If either folder is a link, for example because the cache folder was moved elsewhere and a link left in its place, extraction fails with "Failed to create image cache directory" and writes nothing. When Biorouter cannot find its own cache folder on the computer, extraction is refused with "Images are saved only into Biorouter's own cache folder, and Biorouter could not find one on this computer." rather than writing into the shared temporary folder.
- **The standalone server** (`biorouter mcp webdocuments`, which another MCP client can run) has no folder access, so it refuses every document operation, read or write, with "Document files are opened only through Biorouter's folder access, and this standalone server has none." Its `web_scrape` and `cache` work as before.
- **A `read_only` subagent** keeps the three document tools for their reads alone; each read still passes folder access in the subagent's own chat.

## Which addresses `web_scrape` reaches

The model chooses the URL `web_scrape` fetches, so it reaches public internet addresses only. Before anything is sent, it refuses:

- a scheme other than `http` or `https`;
- `localhost`, names under `.localhost`, `.local`, `.internal` and `.home.arpa`, a single-label name such as `intranet`, and cloud metadata names such as `metadata.google.internal`;
- an address on this computer or a private network: loopback, private (RFC 1918), link-local, carrier-grade NAT (`100.64.0.0/10`), unique-local and other non-global IPv6, IPv4-mapped IPv6, multicast, unspecified, and cloud metadata addresses such as `169.254.169.254` and `fd00:ec2::254`.

A host name is resolved once, and every address it resolves to is checked. The connection goes to those checked addresses, so a DNS answer that changes after the check cannot send it anywhere else. Every redirect hop is checked the same way, up to 10 hops. The fetch never goes through a proxy (`HTTP_PROXY`, `HTTPS_PROXY` or a system proxy), because a proxy resolves the address itself and nothing could check it.

Knowledge ingest from a URL and the knowledge credibility check's page fetch follow the same rule; all three use `crates/biorouter-mcp/src/safe_fetch.rs`. To read a page on this computer or a private network, save it and attach the file.
