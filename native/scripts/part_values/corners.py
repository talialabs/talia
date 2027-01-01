"""Corners, by what has them."""

VALUES = [
    ("KBD", "A key in a control or in what floats, and a checkbox.", "web", CSS, r"--radius-kbd: (\d+)px", same),
    ("BADGE", "A badge, and a key that stands by itself.", "web", CSS, r"--radius-badge: (\d+)px", same),
    ("CHIP", "A row in a panel, and a chip.", "web", CSS, r"--radius-row: (\d+)px", same),
    ("ITEM", "One of several beside each other, and a tooltip.", "web", CSS, r"--radius-item: (\d+)px", same),
    ("CONTROL", "A button, a field, a well with an address or a text in it, and a row of a menu.", "web", CSS, r"--control-radius: ([\d.]+)rem", rem),
    ("CARD", "A card, a menu, and what else floats.", "web", CSS, r"--radius-card: (\d+)px", same),
    ("PANE", "A dialog, and a pane.", "web", CSS, r"--radius-pane: (\d+)px", same),
    ("MODEL_TAG", "The word \"new\" at a model.", "web", CSS, r"--radius-model-tag: (\d+)px", same),
    ("JOINED", "The corner of a message that touches the next one.", "web", CSS, r"--radius-joined: (\d+)px", same),
    ("ROW_CARD", "A small card: a row that is a card itself, a card in a card, a notice.", "web", CSS, r"--radius-row-card: (\d+)px", same),
    ("CARD_INNER", "What fills a card inside its line.", "web", CSS, r"--radius-card-inner: calc\(var\(--radius-card\) - (\d+)px", less("CARD")),
    ("CARD_ROW", "A row in a list inside a card.", "web", CSS, r"--radius-card-list-row: calc\(var\(--radius-card\) - (\d+)px", less("CARD")),
    ("CARD_PICTURE", "A small picture inside a card.", "web", CSS, r"--radius-card-thumbnail: calc\(var\(--radius-card\) - (\d+)px", less("CARD")),
    ("PROJECT_ICON", "The icon of a project, where it is large.", "web", CSS, r"--radius-project-icon: (\d+)px", same),
    ("DETAILS", "The card with a thread's details.", "web", CSS, r"--radius-thread-details: (\d+)px", same),
    ("BASE", "What Tailwind's sizes go by. By itself it is `rounded-lg`.", "web", CSS, r"--radius: ([\d.]+)rem;", rem),
    ("TRAY", "The tray around the message field, `rounded-2xl`.", "web", CSS, r"--radius-2xl: calc\(var\(--radius\) \+ (\d+)px", more("BASE")),
    ("COMPOSER", "The message field in its tray.", "web", CSS, r"--radius-composer: calc\(var\(--radius-2xl\) - (\d+)px", less("TRAY")),
    ("COMPOSER_PILL", "What sends, in the message field.", "web", CSS, r"--radius-composer-pill: calc\(var\(--radius-composer\) - (\d+)px", less("COMPOSER")),
]
