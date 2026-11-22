# A stand-in desktop behind Drop on the recording display: a light page, so the see-through margin shows.
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, Gdk
w = Gtk.Window(title="desktop")
w.set_type_hint(Gdk.WindowTypeHint.DESKTOP)
w.set_decorated(False)
w.move(0, 0)
w.set_default_size(1280, 800)
css = Gtk.CssProvider()
css.load_from_data(b"window { background: linear-gradient(160deg, #e9e4d8, #b9c3d6); } label { color: #3a3f55; font-size: 15px; }")
Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), css, 800)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
box.set_margin_top(360); box.set_margin_start(80)
for t in ["Some page the owner was reading", "Drop drops over it from the top of the screen and leaves it alone when it goes.", "Clicks outside the panel's shape land here."]:
    l = Gtk.Label(label=t); l.set_xalign(0); box.pack_start(l, False, False, 0)
w.add(box)
w.connect("destroy", Gtk.main_quit)
w.show_all()
Gtk.main()
