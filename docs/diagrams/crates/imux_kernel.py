"""imux-kernel's diagrams: the router, and a call's way through it."""

from make import Svg, TEAL, DIM, AMBER, BLUE, EDGE, GROUP


def routing():
    s = Svg(820, 410, "The kernel routes events and calls between the host and its services, in process or out")
    s.text(410, 34, "One router, services in the process and out of it", size=17, weight=650)
    # The host.
    s.box(30, 130, 180, 90, "host: the session", "ServiceId 0 · HOST", edge=TEAL, size=14)
    s.text(120, 244, "publishes its events", size=11, fill=DIM)
    s.text(120, 260, "answers take_host_calls()", size=11, fill=DIM, mono=True)
    # The kernel.
    s.box(300, 90, 220, 170, edge=TEAL, fill=GROUP, rx=12)
    s.text(410, 116, "Kernel", size=16, weight=650, fill=TEAL)
    for i, line in enumerate(("events: topic → subscribers", "calls: method → provider", "lifetimes: gone, restarted", "roles: viewer < operator < admin")):
        s.text(410, 146 + i * 26, line, size=12, fill=DIM)
    s.arrow([(212, 165), (298, 165)], color=TEAL, both=True)
    # Services in this process.
    s.box(610, 70, 180, 70, "local service", "impl Service · Factory", size=14)
    s.text(700, 158, "a panic caught, made again", size=11, fill=AMBER)
    s.arrow([(522, 130), (608, 105)], color=TEAL, both=True)
    # Services in their own process.
    s.box(610, 200, 180, 70, "remote service", "Box<dyn Link>", size=14)
    s.box(610, 290, 180, 46, "its program", "imux service NAME", size=12, dash=True)
    s.arrow([(700, 288), (700, 272)], color=BLUE, both=True)
    s.text(708, 284, "JSON lines", size=10, fill=DIM, anchor="start")
    s.arrow([(522, 220), (608, 235)], color=TEAL, both=True)
    s.text(410, 370, "FromKernel: welcome · refused · event · call · reply", size=12, fill=DIM, mono=True)
    s.text(410, 392, "ToKernel: hello · subscribe · unsubscribe · provide · publish · call · reply", size=12, fill=DIM, mono=True)
    s.add(f'<line x1="60" y1="350" x2="760" y2="350" stroke="{EDGE}" stroke-width="1"/>')
    s.write("crate-imux-kernel-routing")


def call():
    s = Svg(820, 300, "A call goes to the method's provider, or to the host, and its reply back to the caller")
    s.text(410, 34, "A call's way: to whoever provides the method", size=17, weight=650)
    s.box(30, 110, 170, 70, "caller", "Call {id: 7, method}", size=14)
    s.box(325, 110, 170, 70, "Kernel", "its own number for it", edge=TEAL, size=14)
    s.box(620, 70, 170, 60, "provider", "Provide {methods}", size=14)
    s.box(620, 170, 170, 60, "host", "no one provides it", size=14, dash=True)
    s.arrow([(202, 135), (323, 135)], color=TEAL)
    s.text(262, 126, "call", size=11, fill=TEAL)
    s.arrow([(497, 128), (618, 100)], color=TEAL)
    s.arrow([(497, 150), (618, 195)], color=DIM, dash=True)
    s.arrow([(323, 162), (202, 162)])
    s.text(262, 180, "reply, id 7", size=11, fill=DIM)
    rows = (
        "a role below the method's: refused at once, by the call's id",
        "no answer in CALL_WAIT (60 s): an error for the caller",
        "the provider gone: \"service NAME went\"",
    )
    for i, words in enumerate(rows):
        s.text(410, 238 + i * 20, words, size=12, fill=DIM)
    s.write("crate-imux-kernel-call")


DIAGRAMS = [routing, call]
