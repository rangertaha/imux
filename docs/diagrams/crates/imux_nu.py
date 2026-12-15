"""imux-nu's drawing: nu, the plugin, the imux program, a session."""

from make import DIM, TEAL, Svg


def flow():
    s = Svg(820, 280, "nu runs nu_plugin_imux; each command runs the imux program, its JSON made nu values")
    s.text(410, 34, "From nu to a session", size=17, weight=650)
    s.box(30, 90, 170, 100, "nu", "imux panes | where …", size=17)
    s.box(240, 90, 180, 100, "nu_plugin_imux", "msgpack with nu", edge=TEAL, size=15)
    s.box(460, 90, 150, 100, "imux", "run once a command", size=17)
    s.box(650, 90, 140, 100, "session", "its kernel", size=16)
    s.arrow([(202, 125), (238, 125)], color=TEAL)
    s.arrow([(238, 160), (202, 160)])
    s.text(220, 212, "tables, records", size=11, fill=DIM)
    s.arrow([(422, 125), (458, 125)], color=TEAL)
    s.arrow([(458, 160), (422, 160)])
    s.text(440, 212, "JSON on stdout", size=11, fill=DIM)
    s.arrow([(612, 140), (648, 140)], color=TEAL, both=True)
    s.text(410, 250, "the imux program: IMUX_BIN, else the one beside the plugin, else imux on PATH", size=12, fill=DIM)
    s.write("crate-imux-nu-flow")


DIAGRAMS = [flow]
