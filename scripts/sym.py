"""sym.py <map> <raw> [window index ...]: the sampler's raw windows with our own addresses named."""
import bisect, collections, re, sys

BASE = 0x140000000
syms = []
for line in open(sys.argv[1], errors="replace"):
    m = re.match(r"\s*[0-9a-f]{4}:[0-9a-f]{8}\s+(\S+)\s+([0-9a-f]{16})\s", line)
    if m:
        a = int(m.group(2), 16)
        if a >= BASE:
            syms.append((a - BASE, m.group(1)))
syms.sort()
addrs = [s[0] for s in syms]


def demangle(s):
    m = re.match(r"_ZN(.*)E$", s)
    if not m:
        return s
    rest, parts = m.group(1), []
    while rest:
        n = re.match(r"(\d+)", rest)
        if not n:
            break
        k = int(n.group(1))
        parts.append(rest[n.end():n.end() + k])
        rest = rest[n.end() + k:]
    if parts and re.match(r"h[0-9a-f]{16}$", parts[-1]):
        parts.pop()
    out = "::".join(parts)
    for a, b in (("$LT$", "<"), ("$GT$", ">"), ("$u20$", " "), ("$C$", ","), ("..", "::"),
                 ("$u7b$", "{"), ("$u7d$", "}"), ("$RF$", "&"), ("$LP$", "("), ("$RP$", ")")):
        out = out.replace(a, b)
    return out


def name(off):
    i = bisect.bisect_right(addrs, off) - 1
    return demangle(syms[i][1]) if i >= 0 else hex(off)


def fix(key):
    return re.sub(r"expendable_rust\.exe\+0x([0-9a-f]+)", lambda m: name(int(m.group(1), 16)), key)


windows, cur = [], None
for line in open(sys.argv[2], errors="replace"):
    line = line.rstrip("\n")
    if line.startswith("window "):
        cur = [line, collections.Counter(), collections.Counter()]
        windows.append(cur)
        continue
    n, key = line.split(" ", 1)
    n = int(n)
    frames = [fix(f) for f in key.split(" <- ")]
    leaf = frames[0]
    # system code: counted for our function that called it
    own = frames[-1] if len(frames) > 1 else leaf
    sysmod = frames[0].split("+")[0] if len(frames) > 1 else ""
    cur[1][(own + ("   [in " + sysmod + "]" if sysmod else ""))] += n
    kind = "guest" if leaf.startswith("0x") else ("system " + sysmod if sysmod else "host")
    cur[2][kind] += n

def short(f):
    f = re.sub(r"Cs[A-Za-z0-9]{11,14}_\d+", "@", f)
    f = re.sub(r"^_R[A-Za-z0-9_]*?@", "", f)
    return f[:70]


if len(sys.argv) > 4 and sys.argv[3] == "chains":
    # sym.py map raw chains <window> <substring>: the call chains through a function
    w = int(sys.argv[4])
    cur, n_all, chains, incl = -1, 0, collections.Counter(), collections.Counter()
    for line in open(sys.argv[2], errors="replace"):
        line = line.rstrip("\n")
        if line.startswith("window "):
            cur += 1
            continue
        if cur != w:
            continue
        n, key = line.split(" ", 1)
        n = int(n)
        n_all += n
        frames = [short(fix(f)) for f in key.split(" <- ")]
        for f in set(frames):
            incl[f] += n
        if len(sys.argv) > 5 and any(sys.argv[5] in f for f in frames):
            chains[" <- ".join(frames)] += n
    if len(sys.argv) > 5:
        print("through", sys.argv[5], sum(chains.values()) * 100 / n_all)
        for k, n in chains.most_common(14):
            print(f"  {n * 100 / n_all:5.1f}% {k[:330]}")
    else:
        for k, n in incl.most_common(70):
            print(f"  {n * 100 / n_all:5.1f}% {k}")
    sys.exit()

for i, w in enumerate(windows):
    if len(sys.argv) > 3 and str(i) not in sys.argv[3:]:
        if len(sys.argv) > 3:
            continue
    total = sum(w[1].values())
    print(f"== {i}: {w[0]}")
    if len(sys.argv) <= 3:
        continue
    for k, n in w[2].most_common():
        print(f"   kind {n * 100 / total:5.1f}% {k}")
    for k, n in w[1].most_common(45):
        print(f"  {n * 100 / total:5.1f}% {k[:150]}")
