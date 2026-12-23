"""Read only the native Chromium tab strip for an exact owned process."""
import hashlib
import json
import signal
import sys
import time

signal.alarm(12 if sys.argv[2] == "bootstrap" else 4)
import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

Atspi.set_timeout(300, 500)


def children(node):
    count = node.get_child_count()
    if not 0 <= count <= 256:
        raise ValueError("incomplete tab strip")
    for index in range(count):
        child = node.get_child_at_index(index)
        if child is None:
            raise ValueError("incomplete tab strip")
        yield child


def observe(pid):
    desktop = Atspi.get_desktop(0)
    apps = [app for app in children(desktop) if app.get_process_id() == pid]
    if len(apps) != 1:
        return None
    items = []
    frames = [frame for frame in children(apps[0])
              if frame.get_role() == Atspi.Role.FRAME and frame.get_attributes().get("class", "").endswith("BrowserRootView")]
    if not frames:
        return None
    for frame in frames:
        queue = [frame]
        visited = 0
        found_strip = False
        while queue:
            node = queue.pop()
            visited += 1
            if visited > 256:
                raise ValueError("incomplete native frame")
            for child in children(node):
                role = child.get_role()
                if role not in (Atspi.Role.PANEL, Atspi.Role.PAGE_TAB_LIST, Atspi.Role.PAGE_TAB):
                    continue
                kind = child.get_attributes().get("class", "")
                if role == Atspi.Role.PAGE_TAB and kind.endswith("Tab"):
                    close = [item for item in children(child)
                             if item.get_role() == Atspi.Role.PUSH_BUTTON and
                             item.get_attributes().get("class", "").endswith("TabCloseButton")]
                    if len(close) != 1:
                        raise ValueError("incomplete native tab")
                    items.append({"bus": child.app.bus_name, "frame": frame.path,
                                  "tab": child.path, "close": close[0].path,
                                  "close_name": close[0].get_name()})
                elif role in (Atspi.Role.PANEL, Atspi.Role.PAGE_TAB_LIST):
                    # Chromium embeds web content under a document. This walk
                    # stays within native frame, panel and tab-list children.
                    found_strip = found_strip or role == Atspi.Role.PAGE_TAB_LIST
                    queue.append(child)
        if not found_strip:
            return None
    return items


def main():
    pid = int(sys.argv[1])
    session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    address = session.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus",
                                "GetAddress", None, None, Gio.DBusCallFlags.NONE, 800, None).unpack()[0]
    bus_id = hashlib.sha256(address.encode()).hexdigest()
    # A single bounded launch observation may begin before Chromium registers
    # its native window. Due-tab observations never wait for a new application.
    attempts = 45 if sys.argv[2] == "bootstrap" else 1
    for attempt in range(attempts):
        try:
            items = observe(pid)
            if items is not None and (items or sys.argv[2] != "bootstrap"):
                print(json.dumps({"bus_id": bus_id, "tabs":items}))
                return
        except (ValueError, RuntimeError, GLib.Error):
            pass
        if attempt + 1 < attempts:
            time.sleep(0.18)
    sys.exit(1)


if __name__ == "__main__":
    main()
