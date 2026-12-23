"""Operator-side coordination for the Sanitizer owner's deployment adapter."""

from dataclasses import dataclass
from typing import Protocol


@dataclass(frozen=True)
class Consumer:
    name: str
    protocols: frozenset[int]


@dataclass(frozen=True)
class Deployment:
    revision: str
    protocol: int


@dataclass(frozen=True)
class SharedState:
    """One owner snapshot covering the deployment and complete consumer roster."""

    generation: int
    active: Deployment | None
    previous: Deployment | None
    consumers: tuple[Consumer, ...]


class OwnerUnavailable(Exception):
    """The owner adapter could not establish the outcome of its operation."""


class OwnerAdapter(Protocol):
    def snapshot(self) -> SharedState:
        """Observe the authoritative owner state, including a confirmed absence."""

    def probe(self, deployment: Deployment, consumer: Consumer) -> bool:
        """Verify a synthetic protected delivery for the named consumer."""

    def stage(self, revision: str) -> Deployment:
        """Prepare an immutable candidate in isolation for verification."""

    def activate(self, expected: SharedState, candidate: Deployment) -> bool:
        """Switch atomically, preserving state and rollback, or return False without effects."""


@dataclass(frozen=True)
class Result:
    state: str
    guidance: str


class SharedDependency:
    """Called by the trusted operator outside browser-session command dispatch."""

    def __init__(self, owner: OwnerAdapter, consumer: Consumer):
        self.owner = owner
        self.consumer = consumer

    def _check(self, state: SharedState, deployment: Deployment) -> Result:
        consumers = (*state.consumers, self.consumer)
        if any(deployment.protocol not in consumer.protocols for consumer in consumers):
            return Result("incompatible", "Ask the Sanitizer owner to coordinate a revision "
                          "supported by every consumer.")
        if any(self.owner.probe(deployment, consumer) is not True for consumer in consumers):
            return Result("unverified", "Ask the Sanitizer owner to repair protected delivery "
                          "and repeat the synthetic consumer checks.")
        return Result("compatible", "Reuse the existing compatible Sanitizer deployment.")

    def _check_active(self, state: SharedState, deployment: Deployment) -> Result:
        verified = self._check(state, deployment)
        if self.owner.snapshot() != state:
            return _changed()
        return verified

    def ensure(self, revision: str) -> Result:
        """Reuse an existing deployment or install the requested revision on confirmed absence."""
        try:
            state = self.owner.snapshot()
            if state.active is not None:
                result = self._check_active(state, state.active)
                if result.state == "compatible":
                    return Result("reused", result.guidance)
                return result
        except OwnerUnavailable:
            return _unavailable()
        return self._stage_and_activate(state, revision, "installed")

    def doctor(self) -> Result:
        """Check the current deployment without staging or activating a release."""
        try:
            state = self.owner.snapshot()
            if state.active is None:
                return Result("missing", "Ask the Sanitizer owner to select a compatible "
                              "revision for installation.")
            return self._check_active(state, state.active)
        except OwnerUnavailable:
            return _unavailable()

    def upgrade(self, expected_revision: str, revision: str) -> Result:
        """Stage and switch to a reviewed replacement for the exact current release."""
        try:
            state = self.owner.snapshot()
        except OwnerUnavailable:
            return _unavailable()
        if state.active is None or state.active.revision != expected_revision:
            return _changed()
        if revision == expected_revision:
            try:
                return self._check_active(state, state.active)
            except OwnerUnavailable:
                return _unavailable()
        return self._stage_and_activate(state, revision, "upgraded")

    def rollback(self, expected_revision: str, revision: str) -> Result:
        """Restore the exact retained release after checking current consumers."""
        try:
            state = self.owner.snapshot()
            if state.active is None or state.active.revision != expected_revision:
                return _changed()
            if state.previous is None or state.previous.revision != revision:
                return Result("rollback-unavailable", "Ask the Sanitizer owner to verify the "
                              "reviewed rollback revision is still retained.")
            return self._activate(state, state.previous, "rolled-back")
        except OwnerUnavailable:
            return _unavailable()

    def _activate(self, state: SharedState, candidate: Deployment, outcome: str) -> Result:
        verified = self._check(state, candidate)
        if verified.state != "compatible":
            return verified
        try:
            activated = self.owner.activate(state, candidate)
        except OwnerUnavailable:
            return _activation_unconfirmed()
        if activated is not True:
            return _changed()
        try:
            active_state = self.owner.snapshot()
            if active_state.active != candidate or (
                state.active is not None and active_state.previous != state.active
            ):
                return _activation_unconfirmed()
            verified = self._check_active(active_state, candidate)
        except OwnerUnavailable:
            return _activation_unconfirmed()
        if verified.state == "changed":
            return _activation_unconfirmed()
        if verified.state != "compatible":
            return Result("active-unverified", "The selected deployment failed an active delivery "
                          "check. Ask the Sanitizer owner to repair it or review the retained rollback.")
        return Result(outcome, "Protected delivery is verified for every consumer in the owner roster.")

    def _stage_and_activate(self, state: SharedState, revision: str, outcome: str) -> Result:
        try:
            candidate = self.owner.stage(revision)
            if candidate.revision != revision:
                return Result("wrong-revision", "Ask the Sanitizer owner to verify the staged revision.")
            return self._activate(state, candidate, outcome)
        except OwnerUnavailable:
            return _unavailable()


def _unavailable() -> Result:
    return Result("unavailable", "Check the Sanitizer owner connection, then run doctor. "
                  "An unavailable owner cannot establish service absence.")


def _changed() -> Result:
    return Result("changed", "The owner state changed. Run doctor and review the "
                  "current deployment and consumers before proceeding.")


def _activation_unconfirmed() -> Result:
    return Result("activation-unconfirmed", "Check the current owner deployment "
                  "before repeating the change.")
