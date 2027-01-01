"""Heights, icons and room that more than one part has."""

VALUES = [
    ("CONTROL_HIGH", "A button, a field, and a row of a menu.", "calm", CSS, r"--control-height: ([\d.]+)rem", rem),
    ("ROW_HIGH", "A row of a list.", "calm", CSS, r"--row-height: ([\d.]+)rem", rem),
    ("STEP", "One step of room between and around things. The usual ones are 1, 1.5, 2, 3 and 4 of it.", "tailwind", "theme.css", r"--spacing: ([\d.]+)rem", rem),
    ("SIGN_SMALL", "An icon in a badge and beside small words.", "web", UI + "badge.tsx", r"sm:\[&_svg:not\(\[class\*='size-'\]\)\]:size-(\d+)", step),
    ("SIGN", "The usual icon, as the arrow of a select.", "web", UI + "select.tsx", r'<ChevronDownIcon className="size-([\d.]+) ', step),
    ("SIGN_LARGE", "An icon by itself, as the one of a menu's search field.", "web", UI + "menu.tsx", r"left-0 size-([\d.]+) shrink-0", step),
]
