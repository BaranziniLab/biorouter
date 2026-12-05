"""Biorouter BRXT adapter kit, runtime half.

This package is vendored, byte for byte, into every kit adapter as
``src/<package>/_kit/``. Do not edit a vendored copy: change the kit in the
biorouter repository (``scripts/brxt-adapter-kit/brxt_kit/``), then run
``bin/vendor_kit.py`` against the adapter. The adapter's tests compare the
vendored files with the hashes in ``_kit/vendored.json`` and fail on any edit.

Modules:

* ``safe_http``: the only HTTP path an adapter may use. Every credential is
  bound to the origin of its own target and is never sent anywhere else.
* ``spec``: reads and validates an adapter's ``adapter.json``.
* ``tools``: the three tool shapes (``<svc>_status``, ``<svc>_get``,
  ``<svc>_write``), the typed variant, the run check on the Biorouter version,
  and the sunset and tombstone servers.
* ``provenance``: the adapter's provenance record, and the README section,
  NOTICE and manifest ``credits`` rendered from it (kit 1.1.0).
* ``safe_files``: the safe file writer downloads use (kit 1.2.0).
* ``results``: typed results for what a service holds, with labels reduced the
  way Biorouter reduces them (kit 1.2.0).
"""

KIT_VERSION = "1.2.1"

# The first Biorouter release that sends biorouter-host-version; None while none does, so a release build refuses any floor.
HOST_VERSION_RELEASE = None

# The runtime half's own modules (kit 1.2.0). An adapter's build and contract
# test refuse a vendored.json that lists any other file under _kit/, and a file
# in _kit/ that vendored.json does not list. A kit test holds this tuple equal
# to the files in brxt_kit/.
KIT_MODULES = (
    "__init__.py",
    "provenance.py",
    "results.py",
    "safe_files.py",
    "safe_http.py",
    "spec.py",
    "tools.py",
)

__all__ = ["HOST_VERSION_RELEASE", "KIT_MODULES", "KIT_VERSION"]
