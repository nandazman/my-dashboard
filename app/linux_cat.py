"""Animated Calico desktop companion for GTK 3."""
import json
from math import ceil, hypot, pi
from pathlib import Path
from random import randint, shuffle
from time import monotonic

import cairo
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk

PACK = Path(__file__).resolve().parent / "sprites/calico"
SIZE = 96
SETTINGS = Path(GLib.get_user_config_dir()) / "agent-dashboard/sprite.json"


def _pack(folder, size):
    def read(path):
        if not path.is_file() or path.stat().st_size > 8 * 1024 * 1024:
            raise ValueError("invalid sprite file")
        return path.read_bytes()

    manifest = folder / "pack.json"
    about = json.loads(read(manifest)) if manifest.exists() else {}
    margin = about.get("margin", 0)
    strips = {}
    side = size
    pixels = 0
    for mood in ("idle", "sleeping", "working", "asking", "finished", "dragged", "walking"):
        path = folder / f"{mood}.png"
        if mood != "idle" and not path.exists():
            continue
        png = read(path)
        width = int.from_bytes(png[16:20], "big")
        frame = int.from_bytes(png[20:24], "big")
        if (png[:8] != b"\x89PNG\r\n\x1a\n" or png[12:16] != b"IHDR"
                or not 1 <= frame <= 512 or width % frame or not 1 <= width // frame <= 120
                or type(margin) is not int or not 0 <= margin * 2 < frame):
            raise ValueError(f"invalid {mood} frame")
        count = width // frame
        delays = about.get("ms", {}).get(mood, 120)
        if type(delays) is int:
            delays = [delays] * count
        loop = about.get("loop", {}).get(mood, 0)
        if (not isinstance(delays, list) or len(delays) != count
                or any(type(ms) is not int or not 0 <= ms <= 0xffffffff for ms in delays)
                or type(loop) is not int or not 0 <= loop < count):
            raise ValueError(f"invalid {mood} timing")
        scaled = ceil(size * frame / (frame - 2 * margin))
        pixels += count * scaled * scaled
        if scaled > 512 or pixels > 16 * 1024 * 1024:
            raise ValueError("oversized sprite after scaling")
        loader = GdkPixbuf.PixbufLoader.new_with_type("png")
        loader.set_size(scaled * count, scaled)
        loader.write(png)
        loader.close()
        strips[mood] = (loader.get_pixbuf(), [max(30, ms) for ms in delays], loop)
        side = max(side, scaled)
    return side, strips


def load_pack(size):
    folder = SETTINGS.parent / "sprite"
    if (folder / "idle.png").exists():
        try:
            return _pack(folder, size)
        except (OSError, GLib.Error, AttributeError, ValueError, RecursionError) as error:
            print(f"Using Calico instead of {folder}: {error}")
    return _pack(PACK, size)


class Cat:
    def __init__(self, on_open, on_hide):
        self.on_open = on_open
        self.on_hide = on_hide
        self.on_drag = None
        try:
            saved = json.loads(SETTINGS.read_text())
            if not isinstance(saved, dict):
                saved = {}
        except (OSError, ValueError):
            saved = {}
        self.options = {"top": True, "muted": False, "size": SIZE, "walk": False}
        for key, default in self.options.items():
            value = saved.get(key)
            if type(value) is type(default) and (key != "size" or value in (64, 96)):
                self.options[key] = value
        self.size, self.strips = load_pack(self.options["size"])
        self.count = 0
        self.busy = False
        self.walk = None
        self.rested = monotonic() + randint(15, 60)
        self.state = "idle"
        self.animation = None
        self.timer = None
        self.press = None
        self.dragging = False
        self.enabled = saved.get("hidden") is not True
        self.fullscreen = False

        win = self.window = Gtk.Window(title="Calico")
        win.set_decorated(False)
        win.set_resizable(False)
        win.set_size_request(self.size, self.size)
        win.set_skip_taskbar_hint(True)
        win.set_skip_pager_hint(True)
        win.set_accept_focus(False)
        win.set_focus_on_map(False)
        self._layer()
        win.set_app_paintable(True)
        visual = win.get_screen().get_rgba_visual()
        if visual:
            win.set_visual(visual)
        win.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK
                       | Gdk.EventMask.BUTTON1_MOTION_MASK)
        win.connect("draw", self._draw)
        win.connect("button-press-event", self._press)
        win.connect("button-release-event", self._release)
        win.connect("motion-notify-event", self._motion)
        display = win.get_display()
        area = (display.get_primary_monitor() or display.get_monitor(0)).get_workarea()
        at = saved.get("at")
        if isinstance(at, list) and len(at) == 2 and all(type(n) is int and abs(n) < 100000 for n in at):
            area = display.get_monitor_at_point(*at).get_workarea()
        else:
            at = (area.x + area.width, area.y + area.height)
        win.move(*self._inside(*at, area))
        if self.enabled:
            win.show()
            self._refresh()

    def _inside(self, x, y, area):
        return (max(area.x + 12, min(x, area.x + area.width - self.size - 12)),
                max(area.y + 12, min(y, area.y + area.height - self.size - 12)))

    def _save(self):
        settings = dict(self.options, hidden=not self.enabled, at=self.window.get_position())
        try:
            SETTINGS.parent.mkdir(parents=True, exist_ok=True)
            GLib.file_set_contents(str(SETTINGS), json.dumps(settings).encode())
        except (GLib.Error, OSError) as error:
            print(f"Could not save cat settings: {error}")

    def _layer(self):
        above = self.options["top"]
        self.window.set_type_hint(Gdk.WindowTypeHint.NOTIFICATION if above else Gdk.WindowTypeHint.UTILITY)
        self.window.set_keep_above(above)

    def configure(self, action, value):
        if action == "size" and value in (64, 96):
            self.options["size"] = int(value)
            self.size, self.strips = load_pack(self.options["size"])
            self.animation = None
            self.window.set_size_request(self.size, self.size)
            self.window.resize(self.size, self.size)
            x, y = self.window.get_position()
            area = self.window.get_display().get_monitor_at_point(x, y).get_workarea()
            self.window.move(*self._inside(x, y, area))
        elif action in ("top", "mute", "walk") and isinstance(value, bool):
            self.options["muted" if action == "mute" else action] = value
            if action == "top":
                self._layer()
            elif action == "walk":
                self.rested = monotonic()
        else:
            return
        self.walk = None
        self._refresh()
        self._save()

    def set_visible(self, visible):
        self.enabled = visible
        self.sync_visibility()
        self._save()

    def sync_visibility(self):
        self.window.set_visible(self.enabled and not self.fullscreen)
        if not self.window.get_visible():
            self.press = None
            self.dragging = False
            self.walk = None
        self._refresh()

    def set_state(self, state, count):
        if (state, count) != (self.state, self.count):
            self.count = count
            self.state = state
            self._refresh()

    def _refresh(self):
        if self.timer:
            GLib.source_remove(self.timer)
            self.timer = None
        if self.window.get_visible():
            self._tick()

    def _walking(self):
        now = monotonic()
        if not self.options["walk"] or now < self.rested:
            return False
        win = self.window
        display = win.get_display()
        x, y = win.get_position()
        _, px, py = display.get_default_seat().get_pointer().get_position()
        over = x <= px < x + self.size and y <= py < y + self.size
        if self.busy or self.press or self.state in ("asking", "finished") or over:
            if self.walk:
                self.walk = None
                self.rested = now + randint(15, 60)
            return False
        if not self.walk:
            area = display.get_monitor_at_point(x, y).get_workarea()
            distance = randint(80, 399)
            ways = [(dx, dy) for dx in (-distance, 0, distance)
                    for dy in (-distance, 0, distance) if dx or dy]
            shuffle(ways)
            for dx, dy in ways:
                if self._inside(x + dx, y + dy, area) == (x + dx, y + dy):
                    self.walk = (now, x, y, dx, dy)
                    break
            else:
                self.rested = now + 15
                return False
        start, x, y, dx, dy = self.walk
        progress = min(1, (now - start) * 0.45 * self.size / hypot(dx, dy))
        win.move(round(x + progress * dx), round(y + progress * dy))
        if progress == 1:
            self.walk = None
            self.rested = now + randint(15, 60)
        return self.walk is not None

    def _tick(self):
        animate = self.window.get_settings().get_property("gtk-enable-animations")
        name = "dragged" if self.dragging else self.state
        if animate and self._walking():
            name = "walking"
        strip, delays, loop = self.strips.get(name, self.strips["idle"])
        if name != self.animation:
            self.animation = name
            self.index = 0
        if not animate:
            self.index = 0
        side = strip.get_height()
        frame = strip.new_subpixbuf(self.index * side, 0, side, side)
        if name == "walking" and self.walk[3] < 0:
            frame = frame.flip(True)
        self.surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, self.size, self.size)
        cr = cairo.Context(self.surface)
        offset = (self.size - side) // 2
        Gdk.cairo_set_source_pixbuf(cr, frame, offset, offset)
        cr.paint()
        self._marks(cr)
        # Only opaque pixels should intercept clicks on the desktop.
        self.window.input_shape_combine_region(Gdk.cairo_region_create_from_surface(self.surface))
        self.window.queue_draw()
        self.timer = GLib.timeout_add(delays[self.index] if animate else 1000, self._tick)
        self.index += 1
        if self.index == len(delays):
            self.index = loop
        return GLib.SOURCE_REMOVE

    def _marks(self, cr):
        if self.count:
            text = str(min(self.count, 999))
            cr.select_font_face("Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
            cr.set_font_size(13)
            width = cr.text_extents(text).x_advance
            extra = max(0, width / 2 - 6)
            x, y = self.size - 12 - extra, self.size - 12
            cr.set_line_width(1.5)
            cr.arc(x + extra, y, 10.5, -pi / 2, pi / 2)
            cr.arc(x - extra, y, 10.5, pi / 2, 3 * pi / 2)
            cr.close_path()
            cr.set_source_rgb(*((1, .78, .2) if self.state == "asking" else (1, 1, 1)))
            cr.fill_preserve()
            cr.set_source_rgb(.04, .48, .38)
            cr.stroke()
            cr.set_source_rgb(.08, .09, .11)
            cr.move_to(x - width / 2, y + 4.5)
            cr.show_text(text)
        if self.options["muted"]:
            cr.arc(10, 10, 9, 0, 2 * pi)
            cr.set_source_rgb(.08, .09, .11)
            cr.fill()
            cr.set_source_rgb(1, 1, 1)
            cr.set_line_width(1.5)
            cr.move_to(5, 13)
            cr.line_to(6, 10)
            cr.arc(10, 9, 4, pi, 2 * pi)
            cr.line_to(15, 13)
            cr.close_path()
            cr.move_to(5, 5)
            cr.line_to(15, 15)
            cr.stroke()

    def _draw(self, win, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_surface(self.surface, 0, 0)
        cr.paint()
        return True

    def _press(self, win, event):
        if event.button == 1:
            self.press = (event.x_root, event.y_root, *win.get_position())

    def _motion(self, win, event):
        if not self.press:
            return
        start_x, start_y, x, y = self.press
        dx, dy = int(event.x_root - start_x), int(event.y_root - start_y)
        if not self.dragging:
            if max(abs(dx), abs(dy)) < 5:
                return
            self.dragging = True
            if self.on_drag:
                self.on_drag(True)
            self._refresh()
        area = win.get_display().get_monitor_at_point(int(event.x_root), int(event.y_root)).get_workarea()
        win.move(*self._inside(x + dx, y + dy, area))

    def _release(self, win, event):
        # Wait for release so the popup cannot mistake the opening click for an outside press.
        if event.button == 3:
            self.on_hide()
            return
        if event.button != 1 or not self.press:
            return
        self.press = None
        if self.dragging:
            self.dragging = False
            if self.on_drag:
                self.on_drag(False)
            self.rested = monotonic() + randint(15, 60)
            self._refresh()
            self._save()
        else:
            self.on_open()
