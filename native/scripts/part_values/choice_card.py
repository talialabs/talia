"""A card that is one choice."""

# The classes of the web app's card that is one choice of a few.
CHOICE = r'<RadioPrimitive\.Root\s+key=\{option\.driverKind\}\s+value=\{option\.driverKind\}\s+className="'

# The web app's tile that is the choice of light or dark, with its picture over its name.
TILE = r'"flex w-full cursor-pointer flex-col items-stretch '

VALUES = [
    ("CHOICE_HIGH", "How high it is at least.", "web", SIDE + "settings/AddProviderInstanceDialog.tsx", CHOICE + r"[^\"]*min-h-([\d.]+) ", step),
    ("CHOICE_GAP", "Between its sign, its words and its tick.", "web", SIDE + "settings/AddProviderInstanceDialog.tsx", CHOICE + r"[^\"]* gap-([\d.]+) ", step),
    ("CHOICE_PAD_WIDE", "Beside what is in it.", "web", SIDE + "settings/AddProviderInstanceDialog.tsx", CHOICE + r"[^\"]* px-([\d.]+) ", step),
    ("CHOICE_PAD_HIGH", "Over and under it.", "web", SIDE + "settings/AddProviderInstanceDialog.tsx", CHOICE + r"[^\"]* py-([\d.]+) ", step),
    ("CHOICE_APART", "Between two cards.", "web", SIDE + "mcp/UseInAnotherAppDialog.tsx", r'className="grid grid-cols-3 gap-([\d.]+) ', step),
    ("CHOICE_PICTURE_PAD", "Around what is in a card with a large picture.", "web", SIDE + "settings/ThemeSettings.tsx", TILE + r"[^\"]* p-([\d.]+) ", step),
    ("CHOICE_PICTURE_GAP", "Between the picture and its name.", "web", SIDE + "settings/ThemeSettings.tsx", TILE + r"gap-([\d.]+) ", step),
    ("CHOICE_PICTURES_APART", "Between two cards with a large picture.", "web", SIDE + "settings/ThemeSettings.tsx", r'className="grid w-full grid-cols-1 gap-([\d.]+) min-', step),
]
