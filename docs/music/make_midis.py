"""Starter MIDI generator (stdlib only). Run: python -I make_midis.py"""
import struct, os
TPQ = 480
def vlq(n):
    out = [n & 0x7F]; n >>= 7
    while n:
        out.append((n & 0x7F) | 0x80); n >>= 7
    return bytes(reversed(out))
def track(events, bpm, name):
    # events: (abs_tick, status, d1, d2)
    ev = sorted(events, key=lambda e: (e[0], e[1] & 0xF0 != 0x90))
    d = b"\x00\xff\x03" + bytes([len(name)]) + name.encode()
    d += b"\x00\xff\x51\x03" + struct.pack(">I", 60_000_000 // bpm)[1:]
    t = 0
    for tick, st, a, b in ev:
        d += vlq(tick - t) + bytes([st, a, b]); t = tick
    d += b"\x00\xff\x2f\x00"
    return b"MTrk" + struct.pack(">I", len(d)) + d
def save(fn, evs, bpm, name):
    with open(fn, "wb") as f:
        f.write(b"MThd" + struct.pack(">IHHH", 6, 0, 1, TPQ) + track(evs, bpm, name))
def drums():
    s = TPQ // 4; ev = []
    for bar in range(2):
        for step in range(16):
            t = (bar * 16 + step) * s
            def hit(n, v): ev.extend([(t, 0x99, n, v), (t + s // 2, 0x89, n, 0)])
            if step in (0, 10) or (bar == 1 and step == 7): hit(36, 78)   # kick
            if step in (4, 12): hit(38, 70)                              # snare
            if step % 2 == 0: hit(42, 40 if step % 4 else 52)           # soft hats
            if step in (3, 14): hit(38, 22)                              # ghost
    return ev
def chords(spec):
    ev = []
    for i, notes in enumerate(spec):
        for n in notes:
            ev.extend([(i * 4 * TPQ, 0x90, n, 60), ((i + 1) * 4 * TPQ - 20, 0x80, n, 0)])
    return ev
DORIAN = [[50,57,60,64,65], [55,59,62,65,69], [50,57,60,64,65], [48,55,59,64]]   # Dm9 G9 Dm9 Cmaj7
LYDIAN = [[53,57,60,64,67], [55,59,62,64,69], [57,60,64,67,71], [52,55,59,62]]   # Fmaj9#11-ish G6/9 Am9 Em7
here = os.path.dirname(os.path.abspath(__file__))
save(os.path.join(here, "dnb_ambient_drums_170.mid"), drums(), 170, "ambient dnb drums")
save(os.path.join(here, "chords_dorian_85.mid"), chords(DORIAN), 85, "dorian loop")
save(os.path.join(here, "chords_lydian_85.mid"), chords(LYDIAN), 85, "lydian loop")
