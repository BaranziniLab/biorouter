"""Settings for Biorouter chats, read from JupyterLab's own configuration."""

from traitlets import List, TraitError, Unicode, validate
from traitlets.config import Configurable


class BioRouterSettings(Configurable):
    """Set these in `jupyter_server_config.py`, for example:

    c.BioRouterSettings.only_extensions = ["developer", "spoke"]
    """

    only_extensions = List(
        Unicode(),
        default_value=None,
        allow_none=True,
        help=(
            "The only Biorouter extensions that chats in this JupyterLab may use, by "
            "name. An empty list allows none. Leave it unset to use every extension "
            "that Biorouter has turned on. The list can only narrow that set. "
            "Jupyter's own notebook tools are not affected."
        ),
    ).tag(config=True)

    @validate("only_extensions")
    def _check_names(self, proposal):
        for name in proposal["value"] or []:
            if not name.strip() or "," in name or name.startswith("-"):
                raise TraitError(
                    "BioRouterSettings.only_extensions takes one extension name per "
                    f"entry, without commas. This entry cannot be used: {name!r}"
                )
        return proposal["value"]

    def arguments(self) -> list[str]:
        """The arguments for `biorouter acp`. None by default."""
        if self.only_extensions is None:
            return []
        if not self.only_extensions:
            return ["--extensions", "client-only"]
        names = [name.strip() for name in self.only_extensions]
        return ["--only-extensions", ",".join(names)]
