"""imux-mesh's diagrams: where a node sits, how a request is checked, the
trust chain, enrollment, invitations, and a key sealed to a YubiKey."""

from make import Svg, screen, EDGE, TEAL, DIM, BLUE, AMBER, GREEN


def place():
    s = Svg(820, 380, "A node is an extension of one session; shell commands reach it at its door; peers reach it over libp2p")
    s.text(410, 34, "Where a mesh node sits", size=17, weight=650)
    # This machine.
    s.box(20, 60, 500, 300, edge=EDGE, fill="#171a20", rx=12)
    s.text(40, 84, "this machine", size=12, fill=DIM, anchor="start")
    s.box(40, 100, 170, 70, "session", "imux server", size=15)
    s.box(280, 100, 220, 110, edge=TEAL, fill="#1d2128")
    s.text(390, 126, "imux mesh", size=15, weight=650, fill=TEAL)
    s.text(390, 146, "extension (admin)", size=11, fill=DIM)
    s.text(390, 168, "cli.rs: mesh.* methods", size=11, fill=DIM, mono=True)
    s.text(390, 186, "node.rs: the libp2p node", size=11, fill=DIM, mono=True)
    s.arrow([(212, 125), (278, 125)], color=TEAL, both=True)
    s.text(245, 117, "calls", size=10, fill=DIM)
    s.box(40, 200, 170, 60, "imux store", "store.mesh.*", size=14)
    s.arrow([(212, 230), (278, 190)], both=True)
    s.box(280, 240, 220, 50, "door: NAME.mesh", "beside the session's socket", size=13)
    s.arrow([(390, 238), (390, 212)])
    screen(s, 40, 280, 220, 66, "a shell")
    s.text(150, 318, "imux mesh run / stream /", size=11, fill=DIM, mono=True)
    s.text(150, 334, "channel / invite / ca …", size=11, fill=DIM, mono=True)
    s.arrow([(262, 300), (300, 288)])
    # Peers.
    for i, name in enumerate(("laptop", "web1", "ci")):
        y = 90 + i * 90
        s.box(620, y, 170, 64, f"peer {name}", "another session's node", size=14)
        s.arrow([(502, 150), (618, y + 32)], color=BLUE, both=True)
    s.text(705, 352, "QUIC, or TCP + Noise + Yamux", size=11, fill=DIM)
    s.text(705, 368, "calls · streams · channels · gossip", size=11, fill=DIM)
    s.write("crate-imux-mesh-place")



def request():
    s = Svg(820, 300, "A peer's request passes the gate, the guard and the session's own role check, and is audited")
    s.text(410, 34, "What a peer's request goes through", size=17, weight=650)
    steps = (
        ("gate", "allowed by ID,", "or a chain to [ca] root"),
        ("guard", "fresh (30 s), not replayed,", "within its rate, narrowed"),
        ("session", "the method's role", "against the peer's"),
        ("answer", "sent back,", "as Protobuf"),
    )
    for i, (name, a, b) in enumerate(steps):
        x = 30 + i * 196
        s.box(x, 80, 170, 100, edge=TEAL if i < 3 else EDGE)
        s.text(x + 85, 108, name, size=15, weight=650, fill=TEAL if i < 3 else "#e0e2ea")
        s.text(x + 85, 134, a, size=11, fill=DIM)
        s.text(x + 85, 152, b, size=11, fill=DIM)
        if i < 3:
            s.arrow([(x + 172, 130), (x + 194, 130)], color=TEAL)
    s.box(30, 220, 760, 50, edge=AMBER, dash=True)
    s.text(410, 242, "audit: every request answered or refused, as mesh.audit and in audit.log", size=13, fill=AMBER)
    s.text(410, 260, "who, which method, which pane, how it went; never what was typed or read", size=11, fill=DIM)
    for i in range(4):
        x = 30 + i * 196 + 85
        s.arrow([(x, 182), (x, 218)], dash=True)
    s.write("crate-imux-mesh-request")


def chain():
    s = Svg(820, 380, "The root signs a CA; a CA signs nodes and people; a person signs session certificates")
    s.text(410, 34, "The trust chain: root, CA, node or person, session", size=17, weight=650)
    s.box(320, 62, 180, 62, "root", "offline: a YubiKey, or root.key", edge=AMBER, size=16)
    s.box(140, 160, 220, 62, "fleet CA", "ca init · 5 years", edge=TEAL, size=15)
    s.box(460, 160, 220, 62, "issuing CA", "ca init --issuing · 30 days", edge=TEAL, size=15)
    s.arrow([(380, 126), (260, 158)], color=AMBER)
    s.arrow([(440, 126), (560, 158)], color=AMBER)
    s.box(30, 262, 170, 62, "node", "ca sign node · 90 days", size=14)
    s.box(230, 262, 170, 62, "user", "ca sign user · 365 days", size=14)
    s.box(560, 262, 210, 62, "node", "enroll · renewed at 1/3 left", size=14)
    s.arrow([(220, 224), (130, 260)], color=TEAL)
    s.arrow([(270, 224), (310, 260)], color=TEAL)
    s.arrow([(570, 224), (650, 260)], color=TEAL)
    s.box(420, 262, 120, 62, "session", "login · 8 h", size=14, edge=BLUE)
    s.arrow([(402, 293), (418, 293)], color=BLUE)
    s.text(410, 352, "a chain is shown leaf first: [node, ca] or [session, user, ca]; every node checks it up to [ca] root", size=12, fill=DIM)
    s.write("crate-imux-mesh-chain")


def enrollment():
    s = Svg(820, 390, "Enrollment: codes from the issuing node, one used on each server, a certificate back, renewed from the issuer")
    s.text(410, 34, "Enrollment by one-time code", size=17, weight=650)
    s.box(30, 70, 250, 270, edge=TEAL, fill="#171a20", rx=12)
    s.text(155, 96, "issuing machine", size=14, weight=650, fill=TEAL)
    s.text(155, 116, "[ca] issue = \"/srv/issuing\"", size=11, fill=DIM, mono=True)
    s.box(50, 136, 210, 52, "imux mesh ca enroll", "web --count 20 --tags web", size=13)
    s.box(50, 206, 210, 52, "codes", "web-1 … web-20 · once · 1 h", size=13)
    s.arrow([(155, 190), (155, 204)], color=TEAL)
    s.box(50, 276, 210, 50, "signs node certs", "ca.key · ca.cert", size=13)
    s.box(540, 70, 250, 270, edge=BLUE, fill="#171a20", rx=12)
    s.text(665, 96, "a server", size=14, weight=650, fill=BLUE)
    s.box(560, 136, 210, 52, "imux mesh enroll CODE", "as the code's throwaway key", size=13)
    s.box(560, 206, 210, 52, "mesh.join", "root · chain · issuer · bootstrap", size=13)
    s.box(560, 276, 210, 50, "renews", "a third of its time left", size=13)
    s.arrow([(665, 190), (665, 204)], color=BLUE)
    s.arrow([(262, 232), (330, 232), (330, 162), (558, 162)], dash=True)
    s.text(445, 152, "the code, out of band", size=11, fill=DIM)
    s.arrow([(558, 180), (450, 180), (450, 286), (262, 286)], color=TEAL)
    s.text(355, 278, "mesh.enroll: its ID and key, signed", size=11, fill=TEAL)
    s.arrow([(262, 312), (558, 312)], color=TEAL, both=True)
    s.text(410, 330, "mesh.renew (once an hour at most)", size=11, fill=TEAL)
    s.text(410, 368, "the code holds the issuer's ID and addresses, the root's key and a throwaway seed; never the name, tags or role", size=11, fill=DIM)
    s.write("crate-imux-mesh-enroll")


def invitation():
    s = Svg(820, 330, "An invitation: invite prints a code; accept adds the inviter there and tells it this node, signed")
    s.text(410, 34, "Two nodes made peers by an invitation", size=17, weight=650)
    s.box(30, 70, 230, 220, edge=TEAL, fill="#171a20", rx=12)
    s.text(145, 96, "machine A", size=14, weight=650, fill=TEAL)
    s.box(50, 116, 190, 50, "imux mesh invite web1", "--role operator", size=12)
    s.box(50, 222, 190, 50, "adds peer web1", "with the role it gave", size=12)
    s.box(560, 70, 230, 220, edge=BLUE, fill="#171a20", rx=12)
    s.text(675, 96, "machine B", size=14, weight=650, fill=BLUE)
    s.box(580, 116, 190, 50, "imux mesh accept CODE", "--name laptop", size=12)
    s.box(580, 222, 190, 50, "adds peer laptop", "a viewer unless --role", size=12)
    s.arrow([(242, 141), (578, 141)], dash=True)
    s.text(410, 132, "imux-invite-1:… (15 min, once)", size=11, fill=DIM, mono=True)
    s.arrow([(675, 168), (675, 220)], color=BLUE)
    s.arrow([(578, 196), (242, 244)], color=TEAL)
    s.text(410, 178, "mesh.invited, as the throwaway key:", size=11, fill=TEAL)
    s.text(410, 194, "B's ID, key, addresses, signed by B", size=11, fill=TEAL)
    s.text(410, 316, "each side chooses the role it gives the other; the code holds no node's key", size=12, fill=DIM)
    s.write("crate-imux-mesh-invite")


def sealed():
    s = Svg(820, 330, "The node's key sealed to a YubiKey: kept sealed in the store and the state folder; opened with the PIN and a touch")
    s.text(410, 34, "The node's key, sealed to a YubiKey", size=17, weight=650)
    s.box(30, 80, 200, 70, "key seal", "--pkcs11 libykcs11.so 9d", size=15)
    s.box(310, 70, 200, 90, edge=TEAL)
    s.text(410, 98, "sealed key", size=15, weight=650, fill=TEAL)
    s.text(410, 118, "imux-sealed-1:piv:9d:…", size=11, fill=DIM, mono=True)
    s.text(410, 138, "ECDH + XChaCha20-Poly1305", size=11, fill=DIM)
    s.arrow([(232, 115), (308, 115)], color=TEAL)
    s.box(590, 60, 200, 50, "store", "mesh_key", size=14)
    s.box(590, 124, 200, 50, "state folder", "key.sealed · unlock", size=14)
    s.arrow([(512, 100), (588, 85)])
    s.arrow([(512, 130), (588, 149)])
    s.box(30, 220, 200, 70, "node starts", "IMUX_PKCS11_PIN set?", size=15)
    s.box(300, 220, 180, 70, "locked", "mesh.peers says so", size=15, edge=AMBER)
    s.box(620, 220, 170, 70, "running", "key opened: a touch", size=15, edge=GREEN)
    s.arrow([(232, 255), (298, 255)], color=AMBER)
    s.text(265, 246, "no", size=11, fill=AMBER)
    s.arrow([(482, 255), (618, 255)], color=TEAL)
    s.text(550, 246, "imux mesh unlock", size=11, fill=TEAL)
    s.text(550, 274, "PIN asked", size=11, fill=DIM)
    s.curve(130, 292, 400, 330, 700, 292, color=TEAL)
    s.text(410, 324, "yes", size=11, fill=TEAL)
    s.write("crate-imux-mesh-sealed")


DIAGRAMS = [place, request, chain, enrollment, invitation, sealed]
