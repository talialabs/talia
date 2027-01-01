"""A checkbox."""

VALUES = [
    ("CHECKBOX", "The side of a checkbox.", "calm", UI + "checkbox.tsx", r"sm:size-([\d.]+)", step),
    ("CHECK_ICON", "The mark in a checkbox.", "calm", UI + "checkbox.tsx", r"text-current sm:size-([\d.]+)", step),
    ("CHECK_DARK", "How much of the input colour an unticked box is filled with in a dark window.", "calm", UI + "checkbox.tsx", r"dark:not-data-checked:bg-input/(\d+)", part),
]

OWN = ("DASH", "TICK", "INPUT")


def own():
    """The checkbox's two marks, and the input colour of a light window."""
    box, said = source("calm", UI + "checkbox.tsx")
    out = []
    width = re.search(r'strokeWidth="(\d+)"', box)
    paths = re.findall(r'<path d="([^"]+)" />', box)
    if not width or len(paths) < 2:
        sys.exit(f"{said} draws its marks another way")
    drawn = {"DASH": next(one for one in paths if "h" in one), "TICK": next(one for one in paths if "h" not in one)}
    for name, path in drawn.items():
        line = box.count("\n", 0, box.index(path)) + 1
        body = (f'<path d="{path}" fill="none" stroke="currentColor" stroke-width="{width[1]}" '
                'stroke-linecap="round" stroke-linejoin="round"/>')
        out += ["", f"/// The {name.lower()} of a checkbox, on a square of 24.", "///", f"/// `{said}:{line}`",
                f'pub const {name}: &str = r#"{body}"#;']
    css, _ = source("calm", CSS)
    named = re.search(r"--input: var\(--color-([\w-]+)\);", css)
    theme, at = source("tailwind", "theme.css")
    found = named and re.search(rf"--color-{named[1]}: oklch\(([\d.]+)% ([\d.]+) ([\d.]+)\)", theme)
    if not found:
        sys.exit("the input colour of a light window is not a colour of Tailwind's any more")
    line = theme.count("\n", 0, found.start()) + 1
    out += ["", "/// The track of a switch that is off, and the edge of a box, in a light window.", "///",
            f"/// `{at}:{line}` ({named[1]})",
            f'pub const INPUT: &str = "{srgb(float(found[1]) / 100, float(found[2]), float(found[3]))}";']
    return out
