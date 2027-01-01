"""What floats beside what opened it."""

VALUES = [
    ("OPEN", "Something that opens beside what opened it.", "calm", CSS, r"--duration-open: (\d+)ms", ms),
    ("GAP", "How far a popover stands from what opened it.", "web", UI + "popover.tsx", r"sideOffset = (\d+),", same),
    ("SMALLER", "How small a popover and a tooltip are before they come, and after they went.", "web", UI + "popover.tsx", r"data-starting-style:scale-(\d+)", part),
]

SHADOW = r"--float-shadow: 0 (\d+)px (\d+)px -(\d+)px rgb\(0 0 0 / (\d+)%\)"

OWN = ("FLOAT", "FLOAT_DARK")


def own():
    out = []
    found, place = wanted("FLOAT", "calm", CSS, SHADOW)
    for name, what, one in zip(("FLOAT", "FLOAT_DARK"), ("light", "dark"), found):
        down, blur, less, ink = one.groups()
        out += ["", f"/// The shadow under what floats, in a {what} window: how far down, how soft, how much",
                "/// smaller than what throws it, and how dark.", "///", f"/// `{place}`",
                f"pub const {name}: [f32; 4] = [{down}.0, {blur}.0, -{less}.0, {number(int(ink) / 100)[1]}];"]
    return out
