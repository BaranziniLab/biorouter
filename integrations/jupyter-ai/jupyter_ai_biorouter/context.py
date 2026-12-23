"""What Biorouter is told about JupyterLab, sent after the person's words."""

import json
import re
from pathlib import Path

_MENTION = re.compile(r"^@\S+\s+")
_ONE_QUESTION = re.compile("[^?？!.:\n\r\u2028\u2029]+[?？]")
_TOPIC_LIMIT = 512


def without_mention(text: str) -> str:
    """Drop the `@Biorouter` that addresses a message in a shared chat."""
    return _MENTION.sub("", text.strip())


def topic(text: str) -> str | None:
    """The person's question, when it can name a new chat in Biorouter's history.

    Biorouter names a chat from a prompt that is one short question and nothing
    else. The block below would hide that question, so the persona names it.
    """
    question = without_mention(text)
    if len(question) <= _TOPIC_LIMIT and _ONE_QUESTION.fullmatch(question):
        return question
    return None


def _quoted(path: str) -> str:
    """A path as data: one line, in quotes, unable to close the block."""
    absolute = str(Path(path).expanduser().absolute())
    return json.dumps(absolute, ensure_ascii=False).replace("<", "\\u003c")


def jupyter_context(root_dir: str, chat_dir: str) -> str:
    return f"""\
<jupyter-context>
Added by the Jupyter AI persona, not written by the person.
JupyterLab's root folder: {_quoted(root_dir)}
The folder of this chat, where your own shell and file tools normally start: \
{_quoted(chat_dir)}
- Jupyter's notebook tools resolve a relative path from JupyterLab's root folder. \
Give them absolute paths.
- get_open_documents and get_active_notebook show what the person has open.
- Run a notebook that is open in JupyterLab with the notebook tools, in place.
- A run made outside JupyterLab, for example with nbconvert or jupytext, must write \
its results to a different file. JupyterLab keeps its own copy of a notebook, even \
after its tab is closed, and can save it over the results of such a run.
- Do not delete or replace the file of an open notebook. If a notebook tool stops \
answering, do not repeat the call. Ask the person to reload the JupyterLab page.
</jupyter-context>"""
