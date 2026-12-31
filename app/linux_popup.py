"""GTK host for the same local popup used by the Windows sprite."""
import json
from pathlib import Path

import cairo
from gi.repository import Gdk, GLib, Gtk, WebKit2


def waiting_kind(detail):
    return "permission" if detail == "Waiting for permission" else "answer"


def notice(row, kind):
    terminal = row.get("terminal") or {}
    tool = terminal.get("tool") or row.get("source") or "claude"
    live = terminal.get("id") and terminal.get("exited") is None and not terminal.get("closed")
    close = dict(terminal=terminal["id"], tool=tool, only=terminal["only"], dash=terminal.get("dash", False)) if live else None
    subs = []
    for a in row.get("agents", []):
        if a["status"] in ("waiting", "running") or (a["status"] == "unknown" and kind == "working"):
            subs.append(dict(id=a["id"], name=a.get("description") or "Sub-agent",
                             kind=waiting_kind(a.get("waitingFor")) if a["status"] == "waiting" else "working",
                             detail=a.get("waitingFor", "")))
    detail = row.get("waitingFor", "")
    if kind == "answer":
        if not detail:
            detail = next((sub["detail"] for sub in subs if sub["kind"] != "working"), "")
        kind = waiting_kind(detail)
    return dict(id=row["id"], kind=kind, session=row.get("title") or "Untitled session",
                source={"claude": "Claude", "codex": "Codex"}.get(tool, tool),
                folder=row.get("project") or "No project", detail=detail, agents=subs,
                hidden=row.get("hidden", False), close=close, asks=terminal.get("asks", []),
                stop=bool(live and row.get("mainWorking") and not row.get("waiting")))


class Popup:
    def __init__(self, cat, hide, open_session, act, notify):
        self.cat, self.hide, self.open_session, self.act = cat, hide, open_session, act
        self.notify = notify
        self.panel = None
        self.ready = False
        self.rows = []
        self.pending = {}
        self.shown = {}
        self.previous_focus = None
        self.input_time = Gdk.CURRENT_TIME
        self.pressed = False
        self.outside_timer = None
        w = self.window = Gtk.Window(title="Calico notifications")
        w.set_decorated(False)
        w.set_skip_taskbar_hint(True)
        w.set_skip_pager_hint(True)
        w.set_keep_above(True)
        w.set_focus_on_map(False)
        w.set_accept_focus(False)
        w.set_app_paintable(True)
        visual = w.get_screen().get_rgba_visual()
        if visual:
            w.set_visual(visual)
        w.connect("delete-event", self.dismiss)
        cat.window.connect("configure-event", self.place)
        cat.on_drag = self.drag
        v = self.view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
        v.set_background_color(Gdk.RGBA(0, 0, 0, 0))
        manager = v.get_user_content_manager()
        manager.connect("script-message-received::calico", self.receive)
        manager.register_script_message_handler("calico")
        # This privileged bridge is confined to the packaged popup.
        self.uri = Path(__file__).resolve().with_name("ui").joinpath("popup.html").as_uri()
        v.connect("decide-policy", self.policy)
        v.connect("button-press-event", self.input_event)
        v.connect("button-release-event", self.input_event)
        v.connect("key-press-event", self.input_event)
        w.add(v)
        v.show()
        v.load_uri(self.uri)
        GLib.timeout_add_seconds(1, self.check_fullscreen)

    def check_fullscreen(self):
        # XWayland exposes X11 clients only. Compare the client area to avoid maximized windows.
        win = self.cat.window
        active = win.get_screen().get_active_window()
        covers = False
        if active and active.get_type_hint() != Gdk.WindowTypeHint.DESKTOP:
            x, y = win.get_position()
            half = self.cat.size // 2
            area = win.get_display().get_monitor_at_point(x + half, y + half).get_geometry()
            _, left, top = active.get_origin()
            _, _, width, height = active.get_geometry()
            covers = (left <= area.x and top <= area.y
                      and left + width >= area.x + area.width
                      and top + height >= area.y + area.height)
        if covers != self.cat.fullscreen:
            self.cat.fullscreen = covers
            if covers:
                self.pending.update(self.shown)
                self.shown.clear()
                self.dismiss()
                self.send("clear")
                self.window.hide()
            self.cat.sync_visibility()
            if not covers:
                self.update(self.rows, [])
        return GLib.SOURCE_CONTINUE

    def policy(self, view, decision, kind):
        if kind in (WebKit2.PolicyDecisionType.NAVIGATION_ACTION, WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION):
            if decision.get_navigation_action().get_request().get_uri() != self.uri:
                decision.ignore()
                return True
        return False

    def send(self, action, **data):
        if self.ready:
            script = "window.popup(" + json.dumps(dict(data, do=action)) + ");"
            self.view.evaluate_javascript(script, -1, None, None, None, None, None)

    def place(self, *_):
        cat = self.cat.window
        x, y = cat.get_position()
        size = cat.get_size().width
        area = cat.get_display().get_monitor_at_point(x, y).get_workarea()
        right = x + size / 2 > area.x + area.width / 2
        below = y + size / 2 > area.y + area.height / 2
        width = min(440, area.width)
        height = min(486, y - area.y if below else area.y + area.height - y - size)
        self.window.resize(width, max(200, height))
        left = x + size - width if right else x
        self.window.move(max(area.x, min(left, area.x + area.width - width)), y - height if below else y + size)
        self.send("place", right=right, below=below)

    def dismiss(self, *_):
        self.show(None)
        return True

    def drag(self, on):
        if on and self.panel:
            self.dismiss()
        self.send("away", on=on)

    def input_event(self, view, event):
        # WebKit asks for focus asynchronously, after GTK has lost the event timestamp.
        self.input_time = event.time
        if event.type != Gdk.EventType.KEY_PRESS:
            self.pressed = event.type != Gdk.EventType.BUTTON_RELEASE
            if self.pressed and self.window.get_accept_focus() and not self.window.is_active():
                self.window.present_with_time(event.time)
                view.grab_focus()
        return False

    def focus(self, on):
        if on == self.window.get_accept_focus():
            return
        self.window.set_accept_focus(on)
        if on:
            self.previous_focus = self.window.get_screen().get_active_window()
            self.window.present_with_time(self.input_time)
            self.view.grab_focus()
        else:
            previous = self.previous_focus
            self.previous_focus = None
            if not self.window.is_active():
                return
            if previous and previous != self.window.get_window() and not previous.is_destroyed():
                previous.focus(self.input_time)
            if self.panel:
                GLib.timeout_add(150, self.release_if_active)

    def release_if_active(self):
        # KWin can leave keyboard focus on a passive popup if the previous client
        # cannot take it. Remap only if the normal focus transfer has failed.
        if (self.panel and self.window.get_mapped() and self.window.is_active()
                and not self.window.get_accept_focus() and not self.pressed):
            self.window.hide()
            self.window.show()
        return GLib.SOURCE_REMOVE

    def show(self, name):
        if name and not self.cat.window.get_visible():
            return
        self.panel = name
        self.focus(False)
        self.pressed = False
        self.input_time = Gdk.CURRENT_TIME
        if name:
            self.place()
            self.window.show()
            if not self.outside_timer:
                self.outside_timer = GLib.timeout_add(80, self.check_outside)
        self.send("panel", open=name)

    def check_outside(self):
        # A grab would consume the click intended for the other application.
        # XWayland can report a foreign window while the cat or WebKit owns a press.
        if self.panel and self.cat.press is None and not self.pressed:
            pointer = self.window.get_display().get_default_seat().get_pointer()
            under, _, _, mask = self.window.get_screen().get_root_window().get_device_position(pointer)
            if mask & (Gdk.ModifierType.BUTTON1_MASK | Gdk.ModifierType.BUTTON3_MASK):
                if not under or under.get_toplevel() not in (self.window.get_window(), self.cat.window.get_window()):
                    self.dismiss()
        if self.panel:
            return GLib.SOURCE_CONTINUE
        self.outside_timer = None
        return GLib.SOURCE_REMOVE

    def mood(self):
        visible = [item["kind"] for item in self.rows if not item["hidden"]]
        waiting = sum(kind in ("answer", "permission") for kind in visible)
        if waiting or any(kind in ("answer", "permission") for kind in self.shown.values()):
            state = "asking"
        elif "finished" in self.shown.values():
            state = "finished"
        elif "working" in visible:
            state = "working"
        else:
            state = "idle" if visible else "sleeping"
        self.cat.set_state(state, len(visible))
        self.cat.window.get_accessible().set_name(f"Agent Dashboard, {len(visible)} active, {waiting} waiting for you")

    def update(self, rows, new):
        self.rows = rows
        self.send("rows", rows=rows)
        if not self.cat.options["muted"]:
            self.pending.update((item["id"], item["kind"]) for item in new)
        if self.pending and self.ready and not self.cat.fullscreen:
            alerts = [row for row in rows if row["kind"] == self.pending.get(row["id"])]
            self.pending.clear()
            if not self.cat.enabled or self.panel == "list":
                for item in alerts:
                    if not self.cat.enabled or item["hidden"]:
                        self.notify(item)
            elif alerts:
                if self.panel:
                    self.dismiss()
                self.shown.update((item["id"], item["kind"]) for item in alerts)
                self.place()
                self.window.show()
                self.send("toasts", toasts=alerts)
        self.mood()

    def receive(self, manager, result):
        msg = json.loads(result.get_js_value().to_string())
        what = msg["do"]
        if what == "ready":
            self.ready = True
            self.send("options", **self.cat.options)
            self.update(self.rows, [])
            self.show(self.panel)
        elif what == "shape":
            rects = msg["rects"]
            region = cairo.Region()
            for r in rects:
                region.union(cairo.RectangleInt(*map(int, r)))
            self.cat.busy = bool(rects)
            self.window.input_shape_combine_region(region)
            if rects and self.cat.window.get_visible():
                self.window.show()
            elif not self.panel:
                self.window.hide()
        elif what == "open":
            self.dismiss()
            self.open_session(msg["id"])
        elif what == "focus":
            self.focus(msg["on"] and self.panel == "list")
        elif what == "gone":
            self.shown.pop(msg["id"], None)
            self.mood()
        elif what == "menu":
            self.show("menu")
        elif what == "dismiss":
            self.dismiss()
        elif what == "hide":
            self.dismiss()
            self.hide()
        elif what in ("size", "walk", "mute", "top"):
            self.cat.configure(what, msg.get("on", msg.get("px")))
            self.send("options", **self.cat.options)
            if self.cat.options["muted"]:
                self.pending.clear()
                self.send("clear")
            self.dismiss()
        elif what in ("answer", "message", "stop", "close", "forget"):
            self.act(msg)
