"""A group of rows on a page of the settings."""

VALUES = [
    ("GROUP_TITLE", "The size of its heading.", "web", SIDE + "settings/settingsShell.css", r"\[data-settings-page-scroll\] \{\s*--type-title: ([\d.]+)rem", rem),
    ("GROUP_LINE", "How high a line of the heading is.", "web", CSS, r"--text-title--line-height: ([\d.]+)", on("GROUP_TITLE", lambda one, size: float(one) * size)),
    ("GROUP_UNDER", "Between the heading and the words under it.", "web", SIDE + "settings/settingsLayout.tsx", r"justify-between gap-x-4 gap-y-([\d.]+)\"", step),
    ("GROUP_GAP", "Between those and the card.", "web", SIDE + "settings/settingsLayout.tsx", r"hideTitle \? \"relative\" : \"space-y-([\d.]+)\"", step),
    ("GROUP_APART", "Between two groups.", "web", SIDE + "settings/settingsLayout.tsx", r"max-w-\[688px\] gap-([\d.]+)", step),
    ("GROUP_WIDE", "The room at the sides of a row.", "web", SIDE + "settings/settingsLayout.tsx", r"settings-row rounded-card px-3 sm:px-([\d.]+)", step),
    ("GROUP_HIGH", "The room over and under what is in a row.", "web", SIDE + "settings/settingsLayout.tsx", r"\"pt-3 pb-1\" : \"py-([\d.]+)\"", step),
]
