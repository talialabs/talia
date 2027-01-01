"""The size of words by what they are for, at a desktop's width, and their weight. `look.rs` makes its
styles of them."""

VALUES = [
    ("TEXT_TITLE", "The title of a page that stands alone.", "web", CSS, r"@variant sm \{[^}]*--type-title: ([\d.]+)rem", rem),
    ("TEXT_HEADING", "The title of a card that stands alone, as the one to sign in.", "web", UI + "standalone-page.tsx", r"\[font-size:([\d.]+)rem\]", rem),
    ("TEXT_DIALOG", "The title of a dialog.", "web", UI + "dialog.tsx", r"\[font-size:([\d.]+)rem\]", rem),
    ("TEXT_LABEL", "The name of a thing: a setting, a card, a row.", "web", CSS, r"@variant sm \{[^}]*--type-label: ([\d.]+)rem", rem),
    ("TEXT_BODY", "What is read.", "web", CSS, r"@variant sm \{[^}]*--type-body: ([\d.]+)rem", rem),
    ("TEXT_CONTROL", "What is pressed or chosen, and what explains a setting.", "web", CSS, r"--text-control: ([\d.]+)rem", rem),
    ("TEXT_META", "What stands beside: a time, a branch, a count.", "web", CSS, r"@variant sm \{[^}]*--type-meta: ([\d.]+)rem", rem),
    ("TEXT_CAPTION", "A badge, and the smallest words that are read.", "web", CSS, r"@variant sm \{[^}]*--type-caption: ([\d.]+)rem", rem),
    ("TEXT_MICRO", "A small badge.", "web", CSS, r"@variant sm \{[^}]*--type-micro: ([\d.]+)rem", rem),
    ("TEXT_LETTER", "A letter or a number on an icon.", "web", CSS, r"--text-4xs: ([\d.]+)rem", rem),
    ("NORMAL", "The weight of words that are read.", "tailwind", "theme.css", r"--font-weight-normal: (\d+)", same),
    ("MEDIUM", "Of a name and of what is pressed.", "tailwind", "theme.css", r"--font-weight-medium: (\d+)", same),
    ("STRONG", "Of a title.", "tailwind", "theme.css", r"--font-weight-semibold: (\d+)", same),
    ("BOLD", "Of a letter on an icon.", "tailwind", "theme.css", r"--font-weight-bold: (\d+)", same),
]
