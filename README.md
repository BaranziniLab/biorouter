<div align="center">

<img src="ui/desktop/src/images/icon.png" alt="Biorouter" width="120"/>

# UCSF Biorouter

**A free, open-source AI research environment for biomedical science, built for protected health data**

<p>
  <a href="https://opensource.org/licenses/Apache-2.0"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg" alt="Apache 2.0 License"></a>
  <img src="https://img.shields.io/badge/version-1.94.9-tan.svg" alt="Version 1.94.9">
</p>

<a href="https://biorouter.ucsf.edu/download">Download</a> ·
<a href="https://biorouter.ucsf.edu/docs">Documentation</a> ·
<a href="https://biorouter.ucsf.edu/baam">BAAM Marketplace</a> ·
<a href="https://biorouter.ucsf.edu/">Website</a>

</div>

Biorouter is a free, open-source (Apache 2.0) AI research environment for biomedical science, available as a desktop app for macOS, Windows and Linux, a command line tool, and a browser interface (`biorouter serve`). It works with local models (the bundled Llama Server or Ollama), institutional models and commercial APIs, and connects tools through Model Context Protocol (MCP) extensions and skills from the BAAM marketplace. Once a chat has used a private model or private data, Biorouter keeps it off public models while privacy protection is on; this helps prevent accidental disclosure and is not a compliance certification. Used with local models or models your institution hosts and has approved, Biorouter can be part of a HIPAA-compliant workflow; compliance depends on your institution's setup and agreements, and Biorouter itself is not certified. It is built at UCSF, and anyone can download and use it.

Biomedical research asks two things of AI at once. Research is iterative, and an agent can help at every step from idea to report. Patient records, identifiable data and unpublished results must stay inside a secure institutional environment. Existing tools meet one need or the other: commercial agents such as Claude Code and Codex send work to outside servers, while institutional chatbots and model APIs keep data inside but offer no agent. Biorouter is one environment for both: a single interface to local, institutional and public models that keeps private work private.

- **Private work stays private.** The models and connections a chat uses decide whether it is private or public, and private chats are routed only to private models.
- **Share workflows, not data.** A workflow records the models, extensions, prompts and skills behind an analysis, but not its data, so each site reruns it on its own records.
- **Biomedical connectors.** Connectors for electronic health records, the SPOKE knowledge graph, literature, omics and lab systems install with a click or a sentence.

Use Biorouter as an agent in JupyterLab through the Agent Client Protocol (ACP), in a terminal, in the desktop app, or served from a terminal and opened in a browser, with the same agents and privacy settings in each. It is built by Wanjun Gu in the [Baranzini Lab](https://baranzinilab.ucsf.edu/) at UCSF.

## Choose your model

Use the models you prefer, with the same workspace and research tools.

| Option | Examples |
|---|---|
| **Private institutional models** | UCSF Versa API Azure and Versa API Bedrock |
| **Private local models** | Bundled Llama Server or Ollama, running on your computer |
| **Commercial APIs** | OpenAI, Anthropic, Google, Azure OpenAI, Amazon Bedrock, OpenRouter, and more |
| **Coding-agent subscriptions** | Claude Code and Codex through their installed, signed-in command-line tools |

You can also add compatible custom endpoints. Local models are private when they run on your machine; institutional models are private when they use the approved UCSF gateway. Claude Code and Codex use cloud inference and are treated as public providers.

[Model setup](docs/desktop-ui/provider-catalog.md) · [Claude Code and Codex setup](docs/providers/coding-agents/installing-and-signing-in.md)

## Keep private work private

Privacy protection is on by default and applies across chats, knowledge bases, extensions, and subagents.

- **Private chats stay private.** Once a chat uses a private model or data source, Biorouter prevents it from switching to a public model. Changing its classification requires a deliberate user action.
- **Decision models count toward a chat's privacy.** The least private model a chat names decides: a private language model plus a public decision model (for example one on Baseten) makes a new chat public, a decision model on your computer changes nothing, and a chat that is already private refuses a public decision model. Biorouter never widens what a running turn can reach. See [how a chat's tier is set](docs/security/privacy-tiers.md#what-shipped-and-what-did-not).
- **Public models cannot retrieve private context.** Biorouter blocks access to private chats and knowledge bases, and refuses extensions marked private.
- **Delegation respects the boundary.** An agent cannot use a subagent to move work between private and public models.

These controls help prevent accidental disclosure within Biorouter. They do not isolate ordinary files or the physical desktop: a model with shell or approved desktop access can encounter sensitive material there. For patient data or unpublished research, use an appropriate local or institutional model and follow your institution's requirements.

One capability is worth knowing about before you use it: **workspace control ships on**, and its surface includes reading and steering your *other* conversations. A write from a private chat into a different chat raises an approval that shows the payload.

[Privacy protections and limits](docs/security/privacy-tiers.md#what-shipped-and-what-did-not) · [Handling patient and sensitive data](docs/security/data-privacy-and-phi.md) · [Tool permissions](docs/security/permission-modes.md) · [Workspace control](docs/agent-loop/workspace-control.md)

## Built for biomedical research

The [BAAM marketplace](https://biorouter.ucsf.edu/baam) offers AI agents, extensions, and skills for literature review, genomics, single-cell analysis, statistics, and clinical research. Connect tools through the Model Context Protocol (MCP), or add your lab's own workflows and instructions.

Work with papers, genes, diseases, drugs, cohorts, and experimental data in the same conversation. Connectors such as SPOKE Knowledge Graph, UCSF OMOP, and UCSF Clinical Data Warehouse bring knowledge graphs and institutional electronic health records into your research, subject to the access each service requires.

[Browse the marketplace](https://biorouter.ucsf.edu/baam) · [Extensions and skills](docs/extensions/extensions-and-skills-guide.md)

## What you can do

| Task | In Biorouter |
|---|---|
| **Build a research knowledge base** | Ingest papers and documents into linked Markdown pages with source references and version history. Choose BioOKF, the Biomedical Open Knowledge Format, for structured biomedical knowledge. |
| **Explore clinical data** | Query authorized UCSF OMOP and Clinical Data Warehouse sources and build cohorts through their agents. |
| **Connect biological evidence** | Use SPOKE Knowledge Graph to explore relationships among genes, diseases, drugs, and pathways. |
| **Analyze and visualize** | Write and run R or Python, fit machine-learning models, and create figures and interactive dashboards. |
| **Work with desktop software** | Biorouter Copilot can inspect and operate applications on the backend computer, with your approval for each request. |
| **Build and reuse tools** | Create small research applications with Application Drafter, run parallel chats, and save or schedule recurring tasks as workflows. |
| **Work with your lab** | In Crew, chat in channels, share files and give AI agents tasks the whole channel can see, in a workspace one lab member hosts on a shared Linux server. |
| **Dictate and keep your words** | Speak into the composer, the terminal (`Ctrl+T`) or a `biorouter serve` browser. A speech model that Biorouter's own engine runs on the computer hosting your session turns the speech into text, and nothing goes to a third-party speech service. The model is a one-time download of the one you choose from the Baranzini Lab's GitHub, and the Dictionary teaches it your lab's terms. In a browser the microphone needs `localhost` or HTTPS. See [voice dictation](docs/dictation/README.md). |
| **Set a spending limit** | Cap a chat, every chat or the month, in tokens or dollars. A chat stops before the request that would pass the limit. All limits are off until you set one. See [usage limits](docs/agent-loop/usage-limits.md). |
| **Screen and gate with decision models** | Optional fast models that return a yes or no, a choice or a score with probabilities. They can watch a chat, screen many texts, or gate a phase of delegated work. See [decision models](docs/agent-loop/decision-models.md). |

Dictation, usage limits and decision models are on `main` and arrive in the first release after 1.94.1.

Biorouter Copilot keeps observations and approvals separate for each chat. The applications themselves share a desktop, so choose the model before opening sensitive records or research data. See [Biorouter Copilot setup and limits](docs/extensions/built-in/computer-controller.md).

Crew runs in the desktop app and in the `biorouter crew` commands, not in a `biorouter serve` browser. Each member connects with their own server account over SSH. Crew's Private and Public settings decide which AI models may read the workspace, and the stricter of your connection's and the workspace's setting applies. See the [Crew user manual](docs/crew/README.md).

## Get started

1. **[Download Biorouter](https://biorouter.ucsf.edu/download)** for macOS, Windows, or Linux.
2. **Choose a model.** UCSF users can select **Versa API Azure** or **Versa API Bedrock** on the **Institutional** tab. For local inference, choose **Llama Server** and download a model. You can also connect a commercial provider.
3. **Start a chat.** Add a paper or dataset, or install an agent from BAAM.

For example, attach a few papers and ask:

> Summarize these papers and compare the evidence for each proposed mechanism. Link each finding to its source.

The desktop app includes the CLI. After [adding it to your PATH](docs/cli/command-reference.md#setup-path), you can start from a terminal:

```bash
biorouter configure
biorouter
```

For browser access, run `biorouter serve`. It listens on localhost by default. See [browser and server setup](docs/deployment/browser-access.md) for remote access.

## Learn more and contribute

Biorouter uses a shared Rust agent core, an Electron and React desktop app, and MCP extensions. The `biorouterd` backend serves the desktop and browser interfaces through REST and WebSocket APIs.

- [Documentation](docs/README.md): guides and references by topic.
- [Architecture](docs/architecture/system-overview.md): how the components fit together.
- [Knowledge bases and BioOKF](docs/knowledge-base/README.md), [workflows](docs/workflows/README.md), and [Apps SDK](docs/apps-sdk/sdk-reference.md).
- [Crew user manual](docs/crew/README.md): joining or hosting a lab workspace, channels, files, agent tasks and server setup.
- [Contributing](CONTRIBUTING.md): build from source, test, and submit changes.
- [Report an issue](https://github.com/BaranziniLab/biorouter/issues). Report security concerns privately using [SECURITY.md](SECURITY.md).

## Credits and citation

Developed by **Wanjun Gu** at UCSF's [Baranzini Lab](https://baranzinilab.ucsf.edu/), with support from UCSF IT and Information Commons.

Biorouter is licensed under [Apache 2.0](LICENSE). Its design was inspired by the agents below.

- [Claude Code](https://github.com/anthropics/claude-code) (Anthropic): a coding agent for the terminal and the IDE.
- [Codex CLI](https://github.com/openai/codex) (OpenAI): an open source coding agent that runs in the terminal.
- [Gemini CLI](https://github.com/google-gemini/gemini-cli) (Google): an open source AI agent for the terminal.
- [OpenHands](https://github.com/OpenHands/OpenHands): an open source platform for software development agents.
- [Aider](https://aider.chat/): an open source coding agent for the terminal that works with Git.
- [Cline](https://github.com/cline/cline): an open source coding agent for the code editor and the terminal.
- [OpenCode](https://opencode.ai/): an open source coding agent that supports multiple sessions and providers.
- [ForgeCode](https://forgecode.dev/): a terminal coding assistant for planning tasks and generating code.

Biorouter's packages also include components from other open source projects, among them [agent-desktop](https://github.com/vercel-labs/agent-desktop), [llama.cpp](https://github.com/ggml-org/llama.cpp), and the visualization libraries listed in [NOTICE](NOTICE). See [acceptable use](ACCEPTABLE_USAGE.md) and [project governance](GOVERNANCE.md).

If you use Biorouter in your research, please cite:

```bibtex
@software{biorouter2025,
  title  = {UCSF Biorouter: An AI-Powered Integrated Research Environment},
  author = {Gu, Wanjun and Bellucci, Gianmarco and Baranzini, Sergio E.},
  year   = {2025},
  url    = {https://github.com/BaranziniLab/biorouter}
}
```
