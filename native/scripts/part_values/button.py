"""A button."""

VALUES = [
    ("FILLED_HOVER", "A filled button under the pointer.", "calm", UI + "button.tsx", r"bg-action/(\d+)", part),
    ("RED_HOVER", "The red behind what destroys, under the pointer.", "calm", UI + "button.tsx", r"hover:bg-destructive/(\d+) ", part),
    ("RED_ACTIVE", "The same, held down.", "calm", UI + "button.tsx", r":active,\[data-pressed\]\]:bg-destructive/(\d+)", part),
    ("WARNING_REST", "The amber behind a warning's button.", "calm", CSS, r"--warning-surface: color-mix\(in srgb, var\(--warning\) (\d+)%", part),
    ("WARNING_REST_DARK", "The same, in a dark window.", "calm", CSS, r"@variant dark \{[^}]*--warning-surface: color-mix\(in srgb, var\(--warning\) (\d+)%", part),
    ("WARNING_HOVER", "The same amber, under the pointer and held down.", "calm", UI + "button.tsx", r"data-pressed\]\]:bg-warning/(\d+) dark:", part),
    ("WARNING_HOVER_DARK", "The same, in a dark window.", "calm", UI + "button.tsx", r"dark:\[:hover,\[data-pressed\]\]:bg-warning/(\d+)\"", part),
    ("ICON_PULL", "An icon in a button is drawn this much nearer to what is on its two sides.", "calm", UI + "button.tsx", r"\[&_svg\]:-mx-([\d.]+)", step),
]

# The sizes of a button: the const, the name of the size, and what it is. Each is read out of the
# classes of that size and those that every button has.
BUTTONS = [
    ("MICRO", "micro", "A few words in a row of text."),
    ("XS", "xs", "A small button."),
    ("COMPACT", "compact", "In a narrow place."),
    ("SM", "sm", "The usual height, with the icon nearer to its words."),
    ("DEFAULT", "default", "The usual button."),
    ("LG", "lg", "A large one."),
    ("XL", "xl", "The largest."),
    ("ICON_TINY", "icon-tiny", "An icon alone, the smallest."),
    ("ICON_MICRO", "icon-micro", "An icon alone in a row of text."),
    ("ICON_XS", "icon-xs", "An icon alone, small."),
    ("ICON_SM", "icon-sm", "An icon alone, as high as the usual button."),
    ("ICON", "icon", "An icon alone, as high as a large button."),
    ("ICON_LG", "icon-lg", "The largest icon alone."),
]
BUTTON = UI + "button.tsx"

OWN = ("RED", "RED_DARK", "ButtonBox", "ButtonSquare", *(f"BUTTON_{one[0]}" for one in BUTTONS))


def last(pattern, classes):
    """What the last class of that kind says. On a desktop those with `sm:` win over those without,
    whichever comes later: that is the order of the web app's sheet."""
    found = [re.fullmatch(r"(sm:)?" + pattern, one) for one in classes.split()]
    wide = [one[2] for one in found if one and one[1]]
    plain = [one[2] for one in found if one and not one[1]]
    return (wide or plain or [None])[-1]


def reds():
    """The red that a button which destroys is filled with; another in a dark window."""
    css, said = source("calm", CSS)
    theme, _ = source("tailwind", "theme.css")
    light = re.search(r"--error: var\(--color-([\w-]+)\);", css)
    dark = re.search(r"--error: color-mix\(in srgb, var\(--color-([\w-]+)\) (\d+)%, var\(--color-white\)\);", css)
    if not light or not dark or "--destructive: var(--error);" not in css:
        sys.exit(f"{said} mixes the red of what destroys another way")
    out = []
    for name, what, found in (("RED", "a light", light), ("RED_DARK", "a dark", dark)):
        said_so = re.search(rf"--color-{found[1]}: oklch\(([\d.]+)% ([\d.]+) ([\d.]+)\)", theme)
        red = srgb(float(said_so[1]) / 100, float(said_so[2]), float(said_so[3]))
        if found is dark:
            share = int(dark[2]) / 100
            parts = [int(red[at:at + 2], 16) * share + 255 * (1 - share) for at in (1, 3, 5)]
            red = "#" + "".join(f"{round(one):02x}" for one in parts)
        line = css.count("\n", 0, found.start()) + 1
        out += ["", f"/// The ground of a button that destroys, in {what} window.", "///", f"/// `{said}:{line}` ({found[1]})",
                f'pub const {name}: &str = "{red}";']
    return out


def buttons():
    """The box of each size of a button."""
    text, said = source("calm", BUTTON)
    css, _ = source("calm", CSS)
    base = re.search(r'const buttonVariants = cva\(\s*"([^"]*)"', text)
    if not base:
        sys.exit(f"button: {said} has no classes for every button")
    named = lambda name, unit: float(wanted("a button", "calm", CSS, rf"--{name}: ([\d.]+){unit}")[0][0][1])
    radius = named("radius", "rem;") * 16
    less = {name: float(one) for name, one in re.findall(r"--radius-(sm|md): calc\(var\(--radius\) - (\d+)px\)", css)}
    out = ["", "/// The box of a button of one size, in points.", "#[derive(Clone, Copy, Debug, PartialEq)]",
           "pub struct ButtonBox {", "    pub high: f32,", "    /// Left and right of the words.",
           "    pub pad: f32,", "    pub gap: f32,", "    pub corner: f32,", "    pub icon: f32,",
           "    pub words: f32,", "}", "",
           "/// The box of an icon alone.", "#[derive(Clone, Copy, Debug, PartialEq)]", "pub struct ButtonSquare {",
           "    pub high: f32,", "    pub corner: f32,", "    pub icon: f32,", "}"]
    for const, name, what in BUTTONS:
        own = re.search(rf'\n        (?:"{name}"|{name}):\s*"([^"]*)"', text)
        if not own:
            sys.exit(f"button: {said} has no size {name}")
        # An icon beside a field is another size; here none is.
        classes = f"{base[1]} {own[1]}".replace("not-in-data-[slot=input-group]:", "")
        square = name.startswith("icon")
        side = last(r"size-([\d.]+)" if square else r"h-([\d.]+)", classes)
        if side is None and "h-(--control-height)" not in own[1].split():
            sys.exit(f"button: {name} says its height another way")
        corner = last(r"rounded-(sm|md)", classes)
        pad = None if square else last(r"px-\[calc\(--spacing\(([\d.]+)\)-1px\)\]", classes)
        if not square and pad is None:
            sys.exit(f"button: {name} says the room beside its words another way")
        box = {
            "high": step(side) if side else named("control-height", "rem") * 16,
            # A border of 1, which is not seen, makes up for the 1 that is taken off.
            "pad": step(pad) if pad else 0.0,
            "gap": step(last(r"gap-([\d.]+)", classes)),
            "corner": radius - less[corner] if corner else named("control-radius", "rem") * 16,
            "icon": step(last(r"\[&_svg:not\(\[class\*='size-'\]\)\]:size-([\d.]+)", classes)),
            "words": named(f"text-{last(r'text-(body|meta|title)', classes)}", "rem;") * 16,
        }
        if square:
            box = {field: box[field] for field in ("high", "corner", "icon")}
        kind = "ButtonSquare" if square else "ButtonBox"
        line = text.count("\n", 0, own.start(1)) + 1
        out += ["", f"/// {what}", "///", f"/// `{said}:{line}`",
                f"pub const BUTTON_{const}: {kind} = {kind} {{",
                *(f"    {field}: {number(value)[1]}," for field, value in box.items()), "};"]
    return out


def own():
    return reds() + buttons()
