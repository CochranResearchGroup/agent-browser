"""Read-only coordinated release offers for the trusted operator host."""

from collections.abc import Callable, Collection
from dataclasses import asdict, dataclass, replace
from itertools import permutations

from dependency import Deployment, OwnerUnavailable, SharedState


@dataclass(frozen=True)
class ReleaseSet:
    """An exact Agent Browser, Sanitizer and ASBA SDK deployment combination."""

    agent_browser: str
    sanitizer: Deployment
    asba_sdk: str


@dataclass(frozen=True)
class UpgradeOffer:
    state: str
    guidance: str
    owner_generation: int | None = None
    current: ReleaseSet | None = None
    upgrade: tuple[ReleaseSet, ...] = ()
    rollback: tuple[ReleaseSet, ...] = ()


def offer(
    snapshot: Callable[[], SharedState],
    current: ReleaseSet,
    candidate: ReleaseSet,
    qualified: Collection[ReleaseSet],
    *,
    asba_application: str,
    owner_generation: int,
) -> UpgradeOffer:
    """Find a reversible order through owner-qualified release combinations."""
    try:
        owner = snapshot()
        if owner.generation != owner_generation or owner.active != current.sanitizer:
            return _changed()
        if not any(consumer.name == asba_application for consumer in owner.consumers):
            return UpgradeOffer("unconfigured", "Verify the ASBA application in the shared owner roster.")

        def compatible(releases):
            return releases in qualified and all(
                releases.sanitizer.protocol in consumer.protocols for consumer in owner.consumers
            )

        if not compatible(current) or not compatible(candidate):
            return _incompatible()
        changed = tuple(
            field for field in ("asba_sdk", "sanitizer", "agent_browser")
            if getattr(current, field) != getattr(candidate, field)
        )
        if not changed:
            if snapshot() != owner:
                return _changed()
            return UpgradeOffer("current", "The reviewed combination is already selected.",
                                owner.generation, current)

        for order in permutations(changed):
            path = [current]
            for field in order:
                step = replace(path[-1], **{field: getattr(candidate, field)})
                if not compatible(step):
                    break
                path.append(step)
            else:
                if snapshot() != owner:
                    return _changed()
                return UpgradeOffer(
                    "offered", "Review and authorize each step with its product owner. "
                    "Refresh owner state and verify delivery at each step.",
                    owner.generation, current, tuple(path[1:]), tuple(reversed(path[:-1])),
                )
        return _incompatible()
    except OwnerUnavailable:
        return UpgradeOffer("unavailable", "Restore the Sanitizer owner inventory before planning a switch.")


def _changed():
    return UpgradeOffer("changed", "Read back the active Sanitizer deployment and consumer roster, "
                        "then review the exact release combinations again.")


def _incompatible():
    return UpgradeOffer("incompatible", "Qualify the current, proposed and intermediate "
                        "release combinations with the full Sanitizer owner roster.")


def _main():
    import argparse
    import json
    import re
    from pathlib import Path

    from host_setup import (
        _identifier,
        _load_inventory,
        _read_private,
        _require_fields,
        _unique_fields,
    )

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--owner", required=True, help="exact owner principal")
    parser.add_argument("--inventory", type=Path, required=True, help="absolute private owner inventory")
    parser.add_argument("--reviewed-releases", type=Path, required=True,
                        help="absolute private record of reviewed release combinations")
    args = parser.parse_args()

    def revision(value):
        if type(value) is not str or not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", value):
            raise ValueError("exact immutable revision required")
        return value

    def release_set(row):
        _require_fields(row, {"agentBrowser", "sanitizer", "asbaSdk"})
        sanitizer = row["sanitizer"]
        _require_fields(sanitizer, {"revision", "protocol"})
        protocol = sanitizer["protocol"]
        if type(protocol) is not int or protocol < 1:
            raise ValueError("invalid protocol")
        return ReleaseSet(revision(row["agentBrowser"]),
                          Deployment(revision(sanitizer["revision"]), protocol),
                          revision(row["asbaSdk"]))

    try:
        review = json.loads(_read_private(args.reviewed_releases), object_pairs_hook=_unique_fields)
        _require_fields(review, {
            "schema", "owner", "asbaApplication", "ownerGeneration", "current", "candidate", "qualified",
        })
        if review["schema"] != "agent-browser.sanitizer-upgrade.v1" or review["owner"] != args.owner:
            raise ValueError("unexpected release record")
        asba = _identifier(review["asbaApplication"])
        generation = review["ownerGeneration"]
        if type(generation) is not int or generation < 0:
            raise ValueError("invalid owner generation")
        current, candidate = (release_set(review[key]) for key in ("current", "candidate"))
        if current.sanitizer.revision == candidate.sanitizer.revision and current.sanitizer != candidate.sanitizer:
            raise ValueError("one revision cannot have two protocol identities")
        qualified_rows = review["qualified"]
        if type(qualified_rows) is not list or not 1 <= len(qualified_rows) <= 8:
            raise ValueError("invalid qualification matrix")
        qualified = {release_set(row) for row in qualified_rows}
        if len(qualified) != len(qualified_rows):
            raise ValueError("duplicate qualification")
    except (OwnerUnavailable, OSError, RecursionError, ValueError):
        parser.error("invalid or unavailable reviewed release record")

    def snapshot():
        state = _load_inventory(args.inventory, args.owner)
        if state.asba_application != asba:
            raise OwnerUnavailable
        return state

    result = offer(snapshot, current, candidate, qualified,
                   asba_application=asba, owner_generation=generation)
    print(json.dumps(asdict(result)))
    return 0 if result.state in ("offered", "current") else 1


if __name__ == "__main__":
    raise SystemExit(_main())
