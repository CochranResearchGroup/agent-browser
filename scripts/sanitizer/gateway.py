"""Supervisor-owned session. Give the agent only its command socket."""
from contextlib import ExitStack, contextmanager
import json
import os
import socket
import sqlite3
from dataclasses import dataclass, field
from pathlib import Path
from threading import RLock
from types import MappingProxyType

from retained import RetainedObservation, RetainedSource, WITHHELD, record_id


@dataclass(frozen=True)
class Policy:
    """Only the authenticated operator supplies integration settings."""
    enabled: bool = False
    profiles: dict = field(default_factory=dict)

    def effective(self, profile):
        return self.profiles.get(profile, self.enabled)

    def __post_init__(self):
        if type(self.enabled) is not bool or type(self.profiles) is not dict:
            raise ValueError("invalid integration settings")
        if any(type(k) is not str or not k or type(v) is not bool
               for k, v in self.profiles.items()):
            raise ValueError("invalid profile override")
        object.__setattr__(self, "profiles", MappingProxyType(self.profiles.copy()))


_DEFAULT_POLICY = Policy()


def _allowed(check, *args):
    try:
        return check(*args) is True
    except Exception:
        return False


class Runtime:
    """One supervisor-owned admission and delivery boundary per browser runtime.

    The supervisor supplies the same instance to every session on the browser.
    Its isolation check must cover ordinary access outside this gateway.
    """

    def __init__(self, policy=Policy(), *, isolated, settings=None):
        if type(policy) is not Policy or (isolated is not None and not callable(isolated)):
            raise ValueError("invalid runtime settings")
        self._lock = RLock()
        self._policy = policy
        self._settings = settings
        self._settings_snapshot = None
        self._settings_key = None
        self._isolated = isolated
        self._sessions = set()
        self._generation = 0
        self._usable = True
        self._busy = False

    def _available(self, *, require_isolation=False):
        if self._isolated is None:
            return self._usable and not require_isolation
        if self._usable and not _allowed(self._isolated):
            self._usable = False
            self._generation += 1
        return self._usable

    @contextmanager
    def _current_policy(self):
        if self._settings is None:
            yield True
            return
        with ExitStack() as stack:
            ancestor_tasks = {
                (ancestor.agent, ancestor.task)
                for member in self._sessions for ancestor in member._override_ancestors
            }
            try:
                snapshot = stack.enter_context(self._settings.snapshot(ancestor_tasks=ancestor_tasks))
            except (OSError, sqlite3.Error, ValueError):
                yield False
                return
            key = snapshot.revision, snapshot.override_clock_qualified, snapshot.ended_ancestors
            if key != self._settings_key:
                self._policy = Policy(snapshot.enabled(None), {
                    profile: snapshot.enabled(profile) for profile in snapshot.profiles
                })
                self._settings_snapshot = snapshot
                self._settings_key = key
                self._generation += 1
            yield True

    def _temporary(self, session):
        snapshot = self._settings_snapshot
        if snapshot and snapshot.master and snapshot.global_suspension is None:
            return snapshot.temporary(session._override_identity, session._override_ancestors)
        return None

    def _mode(self, session):
        temporary = self._temporary(session)
        return temporary.enabled if temporary is not None else self._policy.effective(session.profile)

    def _mode_agrees(self, session, enabled):
        members = self._sessions | {session}
        if all(self._mode(member) == enabled for member in members):
            return True
        # A conflicting temporary override is withheld pending its own runtime.
        # Peers at the common configured mode retain their existing access.
        return all(self._policy.effective(member.profile) == enabled for member in members)

    def _admit(self, session, requested):
        with self._lock, self._current_policy() as current:
            if not current:
                raise ValueError("settings unavailable")
            profile = session.profile
            enabled = self._mode(session)
            generation = self._generation
            if not self._available(require_isolation=enabled):
                raise ValueError("fresh isolated session required")
            if requested is not None and requested.effective(profile) != enabled:
                raise ValueError("conflicting runtime mode")
            if not self._mode_agrees(session, enabled):
                raise ValueError("conflicting runtime mode")
            if not _allowed(session._authorize, enabled) or generation != self._generation:
                raise ValueError("session admission refused")
            session._bind_host(session._host)
            self._sessions.add(session)

    def _close(self, session):
        with self._lock:
            if session in self._sessions:
                self._sessions.remove(session)
                self._generation += 1

    def _configure(self, session, policy, host):
        with self._lock:
            if session not in self._sessions:
                raise ValueError("closed session")
            if self._settings is not None:
                raise ValueError("use the authenticated settings control")
            enabled = policy.effective(session.profile)
            if not self._available(require_isolation=enabled):
                raise ValueError("fresh isolated session required")
            if any(policy.effective(member.profile) != enabled for member in self._sessions):
                raise ValueError("conflicting runtime mode")
            session._bind_host(host)
            self._policy = policy
            self._generation += 1


class Session:
    """Bind a trusted profile, mode-aware permission check and browser handlers."""

    def __init__(self, profile, ordinary, *, policy=_DEFAULT_POLICY, host=None,
                 runtime=None, authorize=lambda enabled: True, retained=None):
        if type(profile) is not str or not profile:
            raise ValueError("missing profile")
        if type(policy) is not Policy:
            raise ValueError("invalid policy")
        if not callable(authorize):
            raise ValueError("invalid permission check")
        if runtime is None:
            # Ordinary sessions need no isolation attestation. Protected
            # admission requires an explicitly supplied supervisor runtime.
            runtime = Runtime(policy, isolated=None)
        if retained is not None and (
                type(retained) is not RetainedSource
                or (runtime._settings is not None and retained.owner != runtime._settings.owner)):
            raise ValueError("invalid retained observation source")
        self._retained = retained
        self._profile = profile
        self.ordinary = ordinary
        self._runtime = runtime
        self._authorize = authorize
        self._host = host
        self._reference_scope = object()
        self._override_identity = None
        self._override_ancestors = ()
        self._hosted = False
        requested = None if policy is _DEFAULT_POLICY else policy
        runtime._admit(self, requested)

    def _bind_host(self, host):
        bind_profile = getattr(host, "bind_profile", None)
        if callable(bind_profile):
            bind_profile(self.profile)
        self._host = host

    @property
    def profile(self):
        return self._profile

    @property
    def inherited(self):
        with self._runtime._lock:
            return (self._runtime._temporary(self) is None
                    and self.profile not in self._runtime._policy.profiles)

    @property
    def enabled(self):
        with self._runtime._lock:
            return self._runtime._mode(self)

    @property
    def host(self):
        with self._runtime._lock:
            return self._host if self in self._runtime._sessions and self.enabled else None

    def close(self):
        """Withdraw this admission and fence pending delivery, preserving the browser."""
        self._runtime._close(self)

    def configure(self, policy, host=None):
        if type(policy) is not Policy:
            raise ValueError("invalid policy")
        self._runtime._configure(self, policy, host)

    def uses_settings(self, settings):
        return self._runtime._settings is settings

    def bind_override_identity(self, binding, *, ancestors=()):
        """Attach the trusted host admission once and fence earlier observations."""
        runtime = self._runtime
        with runtime._lock:
            if (self not in runtime._sessions or binding.profile != self.profile
                    or runtime._settings is None or binding.operator != runtime._settings.owner):
                raise ValueError("temporary override admission mismatch")
            if self._override_identity is not None and (
                self._override_identity != binding or self._override_ancestors != ancestors
            ):
                raise ValueError("temporary override admission is already bound")
            if self._override_identity is None:
                self._override_identity = binding
                self._override_ancestors = ancestors
                runtime._generation += 1

    @contextmanager
    def isolated_operation(self):
        """Hold runtime admission while a trusted operator performs an isolated effect."""
        runtime = self._runtime
        with runtime._lock:
            yield self in runtime._sessions and runtime._available(require_isolation=True)

    def register_original_containment(self, observer):
        """Only an incident-capable supervisor can host original access."""
        register = getattr(self._runtime, "observe_containment", None)
        return callable(register) and register(self, observer)

    def contain_original_exposure(self):
        """Process a trusted incident notice without sending original bytes."""
        containment = getattr(self._runtime, "contain", None)
        if not callable(containment):
            raise ValueError("original access requires an incident-capable runtime")
        return containment()

    @contextmanager
    def original_operation(self, *, expected=None):
        """Check the exact admission, and fence final publication against changes."""
        runtime = self._runtime
        with runtime._lock, runtime._current_policy() as current:
            stamp = runtime._generation
            enabled = runtime._mode(self)
            admitted = (current and self in runtime._sessions and not runtime._busy
                        and runtime._available(require_isolation=True)
                        and runtime._mode_agrees(self, enabled) and _allowed(self._authorize, enabled)
                        and (expected is None or expected == stamp)
                        and stamp == runtime._generation)
            yield stamp if admitted else None

    def claim_hosted_admission(self):
        """Reserve an isolated session for exactly one hosted task."""
        with self.isolated_operation() as isolated:
            if not isolated or self._hosted:
                raise ValueError("the task requires a fresh isolated session")
            self._hosted = True

    def has_supervisor_isolation(self):
        """Delegation requires the supervisor to contain ordinary access even when disabled."""
        with self.isolated_operation() as isolated:
            return isolated

    @contextmanager
    def scheduled_policy(self, identity_check):
        """Serialize scheduled admission or retrieval with the effective policy."""
        runtime = self._runtime
        with runtime._lock, runtime._current_policy() as current:
            enabled = self.enabled
            generation = runtime._generation
            temporary = runtime._temporary(self)
            if (not current or self not in runtime._sessions
                    or not runtime._available(require_isolation=True)
                    or (temporary is not None
                        and not runtime._settings_snapshot.override_clock_qualified)
                    or not runtime._mode_agrees(self, enabled)
                    or not _allowed(self._authorize, enabled)
                    or not _allowed(identity_check)
                    or generation != runtime._generation):
                yield None
            else:
                yield (generation, enabled), self.host

    def command(self, argv):
        return self._command(argv, lambda response: response)

    def _command(self, argv, deliver, *, identity_check=None, stage=None):
        """Hold any additional owner binding through the same publication fence."""
        refused = {"refused": True}
        if type(argv) is not list or not argv or any(type(s) is not str for s in argv):
            return deliver(refused)

        retained_read = argv[0] == "retained"
        if retained_read:
            refused = {"refused": WITHHELD}
        runtime = self._runtime
        with runtime._lock, runtime._current_policy() as current:
            enabled = self.enabled
            requires_isolation = (enabled or retained_read or stage is not None
                                  or runtime._temporary(self) is not None)
            if (not current or self not in runtime._sessions
                    or not runtime._available(require_isolation=requires_isolation)
                    or runtime._busy
                    or (identity_check is not None and not _allowed(identity_check))):
                return deliver(refused)
            if runtime._temporary(self) is not None and not runtime._settings_snapshot.override_clock_qualified:
                return deliver({"refused": "delegation_clock_unavailable"})
            if not runtime._mode_agrees(self, enabled):
                return deliver({"refused": "temporary_override_isolation_required"}
                               if runtime._temporary(self) is not None else refused)
            generation = runtime._generation
            if (not _allowed(self._authorize, enabled)
                    or (identity_check is not None and not _allowed(identity_check))
                    or generation != runtime._generation):
                return deliver(refused)
            inherited, host = self.inherited, self.host
            fence = getattr(host, "fence_references", None)
            if callable(fence):
                fence(self._reference_scope, generation)
            runtime._busy = True

        try:
            observation = None
            with ExitStack() as delivery:
                scope = getattr(host, "delivery_scope", None)
                if callable(scope):
                    delivery.enter_context(scope())
                try:
                    if retained_read:
                        observation = self._select_retained(argv, delivery)
                        if enabled:
                            if not callable(getattr(host, "publish", None)):
                                raise ValueError(WITHHELD)
                            result = {"result": host.dispatch_retained(observation)}
                        else:
                            result = {"result": observation.reply(observation.content(), protected=False)}
                    else:
                        result = self._execute(argv, enabled, inherited, host)
                except Exception:
                    result = refused
                with runtime._lock, runtime._current_policy() as current:
                    if (not current or not runtime._available(require_isolation=requires_isolation)
                            or generation != runtime._generation
                            or not _allowed(self._authorize, enabled)
                            or (identity_check is not None and not _allowed(identity_check))
                            or (observation is not None and not _allowed(observation.authorized))
                            or generation != runtime._generation
                            or not runtime._mode_agrees(self, enabled)):
                        result = refused
                    # Serialize and write while the generation is still current.
                    if stage is not None and "result" in result:
                        def retain(response, host_fence):
                            if "result" not in response:
                                return deliver(refused)
                            return stage(response, (generation, enabled), host_fence)

                        if not enabled:
                            return retain(result, None)
                        retain_delivery = getattr(host, "retain_delivery", None)
                        if callable(retain_delivery):
                            return retain_delivery(result, retain)
                        return deliver(refused)
                    if (enabled and "result" in result and argv != ["sanitizer", "status"]
                            and hasattr(host, "publish")):
                        def publish(response):
                            return deliver(refused if retained_read and "result" not in response
                                           else response)

                        return host.publish(result, publish)
                    return deliver(result)
        finally:
            with runtime._lock:
                runtime._busy = False

    def _select_retained(self, argv, delivery):
        if (len(argv) != 3 or argv[1] != "read" or not record_id(argv[2])
                or self._retained is None
                or (self._host is not None and self._retained.owner != self._host.identity.user)):
            raise ValueError(WITHHELD)
        observation = delivery.enter_context(self._retained.lease(argv[2]))
        if type(observation) is not RetainedObservation:
            raise ValueError(WITHHELD)
        observation.qualify(argv[2], self._retained.owner, self.profile)
        return observation

    def _execute(self, argv, enabled, inherited, host):
        if argv == ["sanitizer", "status"]:
            result = dict(enabled=enabled, inherited=inherited,
                          connected=host is not None and _allowed(host.connected))
            status = getattr(host, "status", None)
            if callable(status):
                try:
                    details = status()
                except Exception:
                    details = None
                if type(details) is dict:
                    for key in ("lastDelivery", "protection"):
                        if key in details:
                            result[key] = details[key]
            if enabled and not result["connected"]:
                result["protection"] = "Unavailable · Blocked"
            return {"result": result}
        if argv[0] == "sanitizer":
            return {"refused": True}
        if not enabled:
            return {"result": self.ordinary(argv)}
        if host is not None and host.connected() is True:
            result = host.dispatch(argv)
            if result is not None:
                return {"result": result}
        return {"refused": True}


def serve_command_connection(client, dispatch):
    """Deliver a single framed request on an already-admitted connection."""
    client.settimeout(2)
    with client.makefile("rb") as source:
        line = source.readline(65536)
    if not line.endswith(b"\n"):
        return

    def deliver(response):
        payload = json.dumps(response, allow_nan=False).encode()
        if len(payload) > 2_000_000:
            raise ValueError("delivery exceeds transport limit")
        client.sendall(payload + b"\n")

    dispatch(json.loads(line), deliver)


def serve(path, session, stop, *, ready=None, on_ready=None, close_on_stop=False, on_tick=None):
    """Run on the browser thread and announce a bound listener before accepting commands."""
    with ExitStack() as lifetime:
        if close_on_stop:
            lifetime.callback(session.close)
        path = Path(path)
        parent = path.parent.stat()
        if not path.is_absolute() or parent.st_uid != os.geteuid() or parent.st_mode & 0o077:
            raise ValueError("private socket directory required")
        server = lifetime.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
        server.bind(str(path))
        lifetime.callback(path.unlink, missing_ok=True)
        server.listen(8)
        if on_ready is not None:
            on_ready()
        if ready is not None:
            ready.set()
        server.settimeout(0.2)
        while not stop.is_set():
            if on_tick is not None:
                on_tick()
            try:
                client, _ = server.accept()
            except TimeoutError:
                continue
            with client:
                try:
                    serve_command_connection(client, session._command)
                except Exception:
                    continue
