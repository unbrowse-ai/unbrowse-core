# The app the owner was in when they pressed the hotkey: a plain window with a text field, for tools/spotlight.sh.
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk
w = Gtk.Window(title="previous-app")
# ARGB, as most desktop apps' windows are (client-side shadows): KWin has then composited an ARGB window at full
# opacity before Drop's first open, as it has on any desktop in use.
v = w.get_screen().get_rgba_visual()
if v is not None:
    w.set_visual(v)
w.move(0, 0)
w.set_default_size(1280, 800)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
box.set_margin_top(320); box.set_margin_start(120); box.set_margin_end(120)
box.pack_start(Gtk.Label(label="The app the owner was typing in. Drop hands the keys back here."), False, False, 0)
e = Gtk.Entry(); box.pack_start(e, False, False, 0)
w.add(box)
w.connect("destroy", Gtk.main_quit)
w.show_all()
e.grab_focus()
Gtk.main()
