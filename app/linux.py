"""Native GTK desktop for the local dashboard server."""
import json
import os
import re
import subprocess
import sys
import threading
import time
from http.client import HTTPConnection, HTTPException
from pathlib import Path
from urllib.parse import quote

import gi

PORT = int(os.environ.get("AGENT_DASHBOARD_PORT", "4890"))
ENV = dict(os.environ, PORT=str(PORT))
# GTK 3 needs X11 or XWayland for desktop positioning and dragging.
if os.environ.get("DISPLAY"):
    os.environ.setdefault("GDK_BACKEND", "x11,*")

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
gi.require_version("AyatanaAppIndicator3", "0.1")
gi.require_version("Notify", "0.7")
from gi.repository import AyatanaAppIndicator3 as Indicator, Gdk, Gio, GLib, Gtk, Notify, WebKit2

NAME = "Agent Dashboard"
ICON = str(Path(__file__).resolve().parent / "icons/icon.png")
ORIGIN = f"http://127.0.0.1:{PORT}"
SERVER = os.environ["AGENT_DASHBOARD_SERVER"]


def login():
    link = subprocess.check_output([SERVER, "--link"], env=ENV, text=True, timeout=5).strip()
    if not link.startswith(ORIGIN + "/login?"):
        raise ValueError("Invalid dashboard link")
    return link


def request(path, cookie="", body=None, token=None):
    conn = HTTPConnection("127.0.0.1", PORT, timeout=10)
    try:
        headers = {"Cookie": cookie}
        if body is None:
            conn.request("GET", path, headers=headers)
        else:
            headers.update({"Origin": ORIGIN, "X-Open-Token": token, "Content-Type": "application/json"})
            conn.request("POST", path, json.dumps(body), headers)
        response = conn.getresponse()
        return response.status, response.getheader("Set-Cookie", ""), response.read(32 << 20)
    finally:
        conn.close()


def activity(row):
    # Claude's "active" can also mean that its log changed in the past two minutes.
    state = row["status"]
    # Codex can show a prompt before the terminal has a recording.
    if state == "waiting" and row.get("source") == "codex":
        return state
    if (row.get("terminal") or {}).get("only"):
        return "idle"
    if state == "waiting" or row.get("source"):
        return state
    if row.get("mainWorking") or any(
            a["status"] == "running" or (state == "active" and a["status"] == "unknown")
            for a in row["agents"]):
        return "active"
    return "idle"


def open_session(key):
    app.finished.pop(key, None)
    app.refresh.set()
    app.dashboard.show_all()
    app.dashboard.deiconify()
    app.dashboard.present()
    app.view.load_uri(ORIGIN + "/#sessions/" + quote(key, safe="") + "/terminal")


def act(msg):
    what, key = msg["do"], msg["id"]
    path = {"close": "close-session", "forget": "hide"}.get(what, what)
    if what == "stop":
        body = {"session": key, "agent": msg.get("agent")}
    elif what == "forget":
        body = {"sessions": [key], "hidden": True}
    else:
        body = {k: msg[k] for k in ("terminal", "ask", "choice", "text") if k in msg}

    def run():
        ok, message = False, "Could not confirm delivery. Check the terminal before retrying."
        try:
            cookie = app.cookie
            status, _, html = request("/", cookie)
            token = re.search(rb'name="open-token" content="([a-f0-9]{64})"', html)
            if status == 200 and token:
                status, _, data = request("/api/" + path, cookie, body, token[1].decode())
                message = json.loads(data)["message"]
                ok = status == 200
        except (OSError, HTTPException, ValueError, KeyError):
            pass

        def done():
            app.popup.send("did", what=what, id=key, agent=msg.get("agent"), ok=ok, message=message)

        GLib.idle_add(done)
        app.refresh.set()

    threading.Thread(target=run, daemon=True).start()


def update(rows):
    listed, new = [], []
    current = {}
    for row in rows:
        key = row["id"]
        term = row.get("terminal") or {}
        if term.get("closed") or term.get("tool") == "shell":
            continue
        state = activity(row)
        before, reason = app.previous.get(key, (None, ""))
        # Require two quiet polls between the last child report and main completion.
        if state == "idle" and before == "active":
            current[key] = ("quiet", "")
            state = "active"
        else:
            current[key] = (state, row.get("waitingFor", ""))
        live = term and term.get("exited") is None
        finished = before == "quiet" and state == "idle"
        if finished:
            app.finished[key] = time.monotonic()
        elif state != "idle":
            app.finished.pop(key, None)
        recent = key in app.finished and (live or time.monotonic() - app.finished[key] < 86400)
        if state == "idle" and not live and not recent:
            continue
        kind = {"waiting": "answer", "active": "working"}.get(state, "finished" if recent else "idle")
        alert = finished or (app.started and state == "waiting" and
                             (before != state or reason != current[key][1]))
        if app.popup:
            item = app.notice(row, kind)
            listed.append(item)
            if alert:
                new.append(item)
        elif alert:
            label = {"codex": "Codex", "opencode": "opencode"}.get(row.get("source"), "Claude")
            notify(("Finished" if finished else "Needs your answer") + " · " + label, key)
    app.previous = current
    app.started = True
    app.finished = {key: at for key, at in app.finished.items() if key in current}
    if app.popup:
        listed.sort(key=lambda item: ("permission", "answer", "finished", "working", "idle").index(item["kind"]))
        app.popup.update(listed, new)


def follow(view):
    # A separate login keeps tray notifications working when the window is hidden.
    cookie, child = "", None
    reported = False
    while True:
        try:
            if not cookie:
                status, header, _ = request(login()[len(ORIGIN):])
                if status != 302 or not header.startswith("agent-dashboard="):
                    raise ValueError("Dashboard refused login")
                cookie = header.split(";", 1)[0]
                GLib.idle_add(view.load_uri, login())
            status, _, data = request("/api/runs", cookie)
            if status != 200:
                cookie = ""
            else:
                reported = False
                app.cookie = cookie
                GLib.idle_add(update, json.loads(data)["sessions"])
        except ConnectionRefusedError:
            cookie = ""
            if child is None or child.poll() is not None:
                try:
                    child = subprocess.Popen(
                        [SERVER], env=ENV, cwd=Path.home(), start_new_session=True,
                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                    )
                except OSError:
                    if not reported:
                        GLib.idle_add(notify, "Could not start the dashboard server. Retrying.")
                        reported = True
            time.sleep(3)
            continue
        except (OSError, HTTPException, ValueError, subprocess.SubprocessError):
            if not reported:
                GLib.idle_add(notify, "Cannot reach the dashboard. Retrying.")
                reported = True
            cookie = ""
        app.refresh.wait(3)
        app.refresh.clear()


def notify(title, key=None):
    note = Notify.Notification.new(title, None, ICON)
    note.add_action("default", "Open dashboard", lambda *_: open_session(key) if key else app.activate(), None)
    note.show()


def desktop_notice(item):
    title = {"permission": "Needs permission", "answer": "Needs your answer", "finished": "Finished"}
    notify(f'{title[item["kind"]]} · {item["source"]}', item["id"])


def login_item():
    path = Path(GLib.get_user_config_dir()) / "autostart/agent-dashboard-app.desktop"
    item = Gtk.CheckMenuItem(label="Start at login")
    item.set_active(path.is_file())

    def toggle(button):
        try:
            if button.get_active():
                launcher = str(Path(__file__).resolve().with_name("linux.sh"))
                escaped = re.sub(r'(["`$\\])', r'\\\1', launcher).replace("%", "%%")
                entry = GLib.KeyFile()
                for key, value in (("Type", "Application"), ("Name", NAME),
                                   ("Exec", f'"{escaped}" --hidden')):
                    entry.set_string("Desktop Entry", key, value)
                path.parent.mkdir(parents=True, exist_ok=True)
                entry.save_to_file(str(path))
            else:
                path.unlink(missing_ok=True)
        except (OSError, GLib.Error):
            with button.handler_block(connection):
                button.set_active(path.is_file())
            notify("Could not change Start at login.")

    connection = item.connect("toggled", toggle)
    return item


def navigate(view, decision, kind):
    if kind not in (WebKit2.PolicyDecisionType.NAVIGATION_ACTION,
                    WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION):
        return False
    uri = decision.get_navigation_action().get_request().get_uri()
    if uri.startswith(ORIGIN + "/") and kind == WebKit2.PolicyDecisionType.NAVIGATION_ACTION:
        return False
    decision.ignore()
    if uri.startswith(("http://", "https://")):
        Gio.AppInfo.launch_default_for_uri(uri, None)
    return True


def startup(app):
    Notify.init(NAME)
    app.hidden_start = "--hidden" in sys.argv
    app.refresh = threading.Event()
    app.finished = {}
    app.previous = {}
    app.started = False
    app.cookie = ""
    window = app.dashboard = Gtk.ApplicationWindow(application=app, title=NAME)
    window.set_default_size(1280, 860)
    window.set_icon_from_file(ICON)
    window.connect("delete-event", lambda win, event: win.hide_on_delete())
    view = app.view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
    view.connect("decide-policy", navigate)
    window.add(view)
    menu = Gtk.Menu()
    for text, action in [("Open dashboard", app.activate), ("Quit (the server keeps running)", app.quit)]:
        item = Gtk.MenuItem(label=text)
        item.connect("activate", lambda _, fn=action: fn())
        menu.append(item)
    menu.insert(login_item(), 1)
    app.popup = app.cat = None
    if Gdk.Display.get_default().__gtype__.name == "GdkX11Display":
        toggle = Gtk.CheckMenuItem(label="Show cat")
        toggle.set_active(True)
        try:
            gi.require_foreign("cairo")
            from linux_cat import Cat
            from linux_popup import Popup, notice
            app.notice = notice
            app.cat = Cat(lambda: app.popup.show(None if app.popup.panel == "list" else "list"),
                          lambda: app.popup.show("menu"))
            app.popup = Popup(app.cat, lambda: toggle.set_active(False), open_session, act, desktop_notice)
            toggle.set_active(app.cat.enabled)
        except (ImportError, OSError, GLib.Error) as error:
            print(f"Calico unavailable: {error}", file=sys.stderr)
        else:
            sessions = Gtk.MenuItem(label="Active sessions")
            sessions.connect("activate", lambda _: app.popup.show("list"))

            def visible(item):
                sessions.set_sensitive(item.get_active())
                if not item.get_active():
                    app.popup.dismiss()
                    app.popup.send("clear")
                app.cat.set_visible(item.get_active())
            toggle.connect("toggled", visible)
            sessions.set_sensitive(toggle.get_active())
            menu.insert(toggle, 1)
            menu.insert(sessions, 1)
    menu.show_all()
    app.tray = Indicator.Indicator.new("agent-dashboard", ICON, Indicator.IndicatorCategory.APPLICATION_STATUS)
    app.tray.set_menu(menu)
    app.tray.set_status(Indicator.IndicatorStatus.ACTIVE)
    threading.Thread(target=follow, args=(view,), daemon=True).start()


def activate(app):
    if app.hidden_start:
        app.hidden_start = False
        return
    window = app.dashboard
    window.deiconify()
    window.show_all()
    window.present()


if __name__ == "__main__":
    GLib.set_application_name(NAME)
    app = Gtk.Application(application_id="local.agent_dashboard.desktop")
    app.connect("startup", startup)
    app.connect("activate", activate)
    sys.exit(app.run([sys.argv[0]]))
