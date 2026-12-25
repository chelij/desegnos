"""Private native fixture, never launch against the user's session bus."""
import dbus, dbus.service, os, pathlib, sys
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

assert os.environ.get("DISPLAY", "").startswith(":")
assert int(os.environ["DISPLAY"].split(":")[1].split(".")[0]) >= 90
assert os.environ.get("GPUI_EDITOR_EVIDENCE")
folder = pathlib.Path(sys.argv[1])
assert folder == pathlib.Path(os.environ["GPUI_EDITOR_EVIDENCE"])
preference = folder / "mock-reduced-motion"
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus=bus, do_not_queue=True)
namespace = "org.freedesktop.appearance"
interface = "org.freedesktop.portal.Settings"
class Settings(dbus.service.Object):
    current = int(preference.read_text())
    @dbus.service.method(interface, in_signature="ss", out_signature="v")
    def Read(self, ns, key):
        print("Read", ns, key, self.current, flush=True)
        return dbus.UInt32(self.current if ns == namespace and key == "reduced-motion" else 0, variant_level=1)
    @dbus.service.method(interface, in_signature="as", out_signature="a{sa{sv}}")
    def ReadAll(self, namespaces):
        return {namespace: {"reduced-motion": dbus.UInt32(self.current), "color-scheme": dbus.UInt32(0)}}
    @dbus.service.signal(interface, signature="ssv")
    def SettingChanged(self, ns, key, value):
        pass
    def tick(self):
        try:value = int(preference.read_text())
        except (OSError, ValueError):return True
        if value in (0, 1) and value != self.current:
            self.current = value
            self.SettingChanged(namespace, "reduced-motion", dbus.UInt32(value, variant_level=1))
            print("SettingChanged", value, flush=True)
        return True
obj = Settings(name, "/org/freedesktop/portal/desktop")
GLib.timeout_add(25, obj.tick)
print("ready private motion portal", flush=True)
GLib.MainLoop().run()
