"""A list whose rows come and go."""

VALUES = [
    ("SHIFT", "What moves in its place: a row of a list.", "web", SIDE + "Sidebar.motion.ts", r'duration: (\d+), easing: "ease-out"', ms),
    ("WAY", "The rows of a list give way to the one on the pointer.", "dnd", "sortable.esm.js", r"defaultTransition = \{\n  duration: (\d+),\n  easing: 'ease'", ms),
    ("GONE", "The part of the time in which a row that leaves is still seen.", "web", SIDE + "Sidebar.motion.ts", r"EXIT_FADE_END = ([\d.]+)", same),
    ("HERE", "The part of the time after which a row that comes is seen.", "web", SIDE + "Sidebar.motion.ts", r"ENTRY_FADE_START = ([\d.]+)", same),
    ("DROP", "How far, at most, a row comes down or goes down that has none above it to go with.", "web", SIDE + "Sidebar.motion.ts", r"rowTravel = \(height: number\) => Math.min\(height, (\d+)\)", same),
    ("FAR", "A row that would slide further than this many rows fades out and in instead.", "web", SIDE + "Sidebar.motion.ts", r"MAX_SLIDE_ROWS = ([\d.]+)", same),
    ("MOST", "So many rows come and go with a movement at once.", "web", SIDE + "Sidebar.motion.ts", r"MAX_FADED_ROWS_PER_UPDATE = (\d+)", int),
]

# A part of a movement: the web app sets when it is over, or when it begins, by how far the whole has
# come and not by the clock. The name, what it is, and from where to where.
PIECES = [
    ("leaving", "What is seen of a row that leaves: the first part of the list's movement.", None, "EXIT_FADE_END"),
    ("coming", "What is seen of a row that comes: the last part of the list's movement.", "ENTRY_FADE_START", None),
]

OWN = ("leaving", "UNSEEN", "coming")


def piece(points, low, high):
    """The part of the curve where it goes from `low` to `high`: when it begins and ends, and the
    points of a curve that goes from 0 to 1 there."""
    ends = [(0.0, 0.0), points[:2], points[2:], (1.0, 1.0)]

    def split(curve, at):
        rows = [curve]
        while len(rows[-1]) > 1:
            rows.append([tuple(a + (b - a) * at for a, b in zip(*pair)) for pair in zip(rows[-1], rows[-1][1:])])
        return [row[0] for row in rows], [row[-1] for row in reversed(rows)]

    def reaches(curve, height):
        near, far = 0.0, 1.0
        for _ in range(60):
            middle = (near + far) / 2
            if split(curve, middle)[0][-1][1] < height:
                near = middle
            else:
                far = middle
        return near

    curve = split(ends, reaches(ends, high))[0] if high < 1 else ends
    if low > 0:
        curve = split(curve, reaches(curve, low))[1]
    (left, down), (right, up) = curve[0], curve[-1]
    inside = [((x - left) / (right - left), (y - down) / (up - down)) for x, y in curve[1:3]]
    return left, right, [one for point in inside for one in point]


def own():
    file = SIDE + "Sidebar.motion.ts"
    long = float(wanted("SHIFT", "web", file, r'duration: (\d+), easing: "ease-out"')[0][0][1]) / 1000
    points = [float(one) for one in NAMED["ease-out"].split(",")]
    out = []
    for name, what, begins, ends in PIECES:
        ways = [wanted(name, "web", file, one + r" = ([\d.]+)") if one else None for one in (begins, ends)]
        low, high = (float(one[0][0][1]) if one else other for one, other in zip(ways, (0, 1)))
        place = next(one[1] for one in ways if one)
        start, end, inside = piece(points, low, high)
        if start > 0:
            out += ["", f"/// How long a row that comes is not seen yet, in seconds.", "///", f"/// `{place}`",
                    f"pub const UNSEEN: f32 = {number(start * long)[1]};"]
        inside = ", ".join(number(one)[1] for one in inside)
        out += ["", f"/// {what}", "///", f"/// `{place}`", "#[must_use]", f"pub fn {name}() -> Curve {{",
                f"    Curve::tween({number((end - start) * long)[1]}, Easing::cubic({inside}))", "}"]
    return out
