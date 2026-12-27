"""The diagram of the page on relays on a cloud (docs/cloud.md)."""

from make import DIM, TEAL, Svg


def cloud_relays():
    s = Svg(820, 390, "imux cloud makes relays with OpenTofu; nodes that cannot reach each other meet at one")
    s.text(410, 34, "Relays on Google Cloud, made from here", size=17, weight=650)
    s.box(30, 75, 200, 70, "imux cloud add eu", "shows the servers, asks yes")
    s.arrow([(232, 110), (298, 110)], color=TEAL)
    s.box(300, 75, 180, 70, "OpenTofu", "does what was shown")
    s.arrow([(482, 110), (538, 110)], color=TEAL)
    s.box(540, 60, 250, 175, edge=TEAL, rx=12)
    s.text(665, 86, "your Google Cloud project", size=14, weight=650, fill=TEAL)
    s.box(560, 100, 210, 50, "Secret Manager", "each relay's key")
    s.box(560, 170, 210, 50, "relay eu", "an address of its own")
    s.arrow([(665, 152), (665, 168)])
    s.box(30, 285, 200, 60, "laptop", "behind a home router")
    s.box(590, 285, 200, 60, "web1", "behind a firewall")
    s.arrow([(130, 283), (130, 195), (558, 195)], both=True)
    s.arrow([(690, 283), (690, 222)], both=True)
    s.arrow([(232, 315), (588, 315)], color=DIM, dash=True)
    s.text(410, 306, "no way straight through", size=12, fill=DIM)
    s.text(345, 187, "sealed: the relay cannot read it", size=12, fill=DIM)
    s.text(410, 374, "The relay serves only the nodes your mesh's CA certified", size=12, fill=DIM)
    s.write("cloud-relays")


DIAGRAMS = (cloud_relays,)
