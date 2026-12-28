"""Disposable wire probe for a staged Sanitizer revision and one consumer."""

import json
import sys
from contextlib import closing
from pathlib import Path


def probe(release, store, endpoint, application):
    # Invoked with Python -I. Both packages must come from the Git archive,
    # regardless of which Sanitizer revision a developer has installed.
    sys.path[:0] = [str(release / "src"), str(release / "client/src")]
    from sanitizer import __file__ as service_module
    from sanitizer.delivery import Broker, Identity
    from sanitizer.transport import serve
    from sanitizer_client import __file__ as client_module
    from sanitizer_client import redeem

    for module in (service_module, client_module):
        if not Path(module).resolve().is_relative_to(release.resolve()):
            raise RuntimeError("probe loaded an unpinned Sanitizer package")

    initialize = not store.exists()
    broker = Broker(store, lambda: (10, 11))
    with closing(broker.db):
        if initialize:
            broker.activate("synthetic-owner", [
                {"app": "agent-browser",
                 "rules": [{"search": "synthetic-customer", "replace": "[browser]"}]},
                {"app": "scrapaper",
                 "rules": [{"search": "synthetic-customer", "replace": "[paper]"}]},
                {"name": "Linked profiles", "link_id": "0" * 32, "context": "browser",
                 "profile_scopes": {
                     "agent-browser": {"include": ["browser-fixture"]},
                     "scrapaper": {"include": ["paper-fixture"]},
                 },
                 "rules": [{"search": "shared-marker", "replace": "[shared]"}]},
            ])
        host = Identity("host", "synthetic-owner", application, "fixture-session")
        grant = broker.grant(Identity("agent", *host.binding))
        profile = {"agent-browser": "browser-fixture", "scrapaper": "paper-fixture"}[application]
        with serve(broker, str(endpoint)):
            return [
                redeem(str(endpoint), grant, broker.capture(
                    host, "synthetic-customer shared-marker", context="browser", profile_id=profile_id,
                    page={"url": "https://example.invalid/synthetic", "title": "Synthetic owner fixture"},
                ))
                for profile_id in (profile, "unlinked-profile")
            ]


if __name__ == "__main__":
    release, store, endpoint, application = sys.argv[1:]
    print(json.dumps(probe(Path(release), Path(store), Path(endpoint), application)))
