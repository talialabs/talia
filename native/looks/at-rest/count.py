#!/usr/bin/env python3
"""count.py <frame log> <poll log> <from, unix ms> <to, unix ms> <offset ms>: frames and polls of that time, and who asked."""
import json, sys, collections as c
frames, polls, a, b = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
def read(p):
    out = []
    try:
        for line in open(p):
            try: out.append(json.loads(line))
            except ValueError: pass
    except OSError: pass
    return out
A = [p for p in read(polls) if a <= p["t"] <= b]
P = [p for p in A if "us" in p]; V = [p["view"] for p in A if "view" in p]
# frame times are on a monotonic clock: only the lines written between the two marks are given
F = read(frames)
s = (b - a) / 1000
if V: print(f"  the whole view built {len(V)/((b-a)/1000):.1f}/s, {sum(V)/len(V)/1000:.2f} ms each")
def top(k, n=6): return "; ".join(f"{x} {v/s:.1f}/s" for x, v in c.Counter(k).most_common(n))
kind = lambda f: "cheap step" if f.get("looped") is not None else "full frame"
def area(f):
    d = f.get("damage")
    return sum((r[2]-r[0])*(r[3]-r[1]) for r in d) if d else None
print(f"  frames {len(F)/s:.1f}/s, cpu in frames {sum(f.get('cpu') or 0 for f in F)/1e7/s:.1f}% of a core; polls {len(P)/s:.1f}/s ({sum(p['changed'] for p in P)/s:.1f}/s say changed), {sum(p['us'] for p in P)/1e4/s:.2f}% of a core")
for k in ("cheap step", "full frame"):
    G = [f for f in F if kind(f) == k]
    if not G: continue
    cpu = sorted((f.get("cpu") or 0)/1e6 for f in G); whole = [f for f in G if area(f) is None]
    areas = sorted(area(f) for f in G if area(f) is not None)
    print(f"  {k}: {len(G)/s:.1f}/s, cpu ms median {cpu[len(cpu)//2]:.2f} max {cpu[-1]:.2f}; whole window {len(whole)/s:.1f}/s ({top([str(f.get('whole')) for f in whole],3)}); area median {areas[len(areas)//2] if areas else '-'} px")
full = [f for f in F if kind(f) == "full frame"]
print("  why full:", top([str(f.get("loop_why")) for f in full]))
print("  why:", top([" ".join(f.get("why") or []) if isinstance(f.get("why"), list) else str(f.get("why")) for f in full]))
print("  next:", top([" ".join(f.get("next") or []) for f in F]))
print("  asked:", top([x.split("/src/")[-1] for f in F for x in f.get("asked") or []]))
print("  timers:", top([x.split("/src/")[-1].split(" ")[0] for f in F for x in f.get("wakers") or []]))
print("  loops:", top([x for f in F for x in f.get("loops") or []]))
print("  poll said changed at app.rs line:", top([p["line"] for p in P if p["changed"]]), "| with news", f"{sum(p['news'] for p in P)/s:.1f}/s")
print("  soonest own timer, app.rs line:", top([min(p["wakes"], key=lambda w: w[1])[0] for p in P if p["wakes"]]))
