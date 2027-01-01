"""A dialog with a search field and its rows, as the command palette."""

COMMAND_TSX = UI + "command.tsx"
COMPLETE = UI + "autocomplete.tsx"
# The edge of the field, which is there and not seen, and the 8 points that CSS has for the card's side.
inner = lambda one: rem(one) + 8 + 1

VALUES = [
    ("COMMAND_WIDE", "How wide it is: `max-w-xl`.", "tailwind", "theme.css", r"--container-xl: ([\d.]+)rem;", rem),
    ("COMMAND_HIGH", "The most it takes of the window.", "calm", COMMAND_TSX, r"max-h-(\d+) max-w-xl", step),
    ("COMMAND_MARGIN", "How far it keeps from the window's sides.", "calm", COMMAND_TSX, r"flex-col items-center px-(\d+) ", step),
    ("COMMAND_DOWN", "How far down it stands, of the window's height.", "calm", COMMAND_TSX, r"sm:pt-\[max\(min\((\d+)vh,", part),
    ("COMMAND_LEAST", "And at least so much, over it and under it.", "calm", COMMAND_TSX, r"sm:pb-\[(\d+)vh\]", part),
    ("COMMAND_SIDE", "Left and right of the field.", "calm", CSS, r"--command-shell-inset: ([\d.]+)rem;", rem),
    ("COMMAND_OVER", "Over and under it.", "calm", COMMAND_TSX, r"px-\[var\(--command-shell-inset\)\] py-([\d.]+) ", step),
    ("COMMAND_FIELD", "How high the field is.", "calm", UI + "input.tsx", r"size === \"lg\" && \"h-[\d.]+ leading-[\d.]+ sm:h-([\d.]+) ", step),
    ("COMMAND_WORDS", "How far its words stand from its left end, where the sign is.", "calm", COMMAND_TSX, r"ps-\[calc\(var\(--command-shell-inset\)\+([\d.]+)rem\)\]!", inner),
    ("COMMAND_SIGN", "That sign.", "calm", COMPLETE, r"sm:\[&_svg:not\(\[class\*='size-'\]\)\]:size-(\d+)\"", step),
    ("COMMAND_SIGN_LEFT", "How far from the left end it stands.", "calm", COMMAND_TSX, r"ps-\[calc\(var\(--command-shell-inset\)\+([\d.]+)rem\)\]\">", inner),
    ("COMMAND_SIGN_SEEN", "How much is seen of it.", "calm", COMPLETE, r"opacity-(\d+) has-\[\+\[data-size=sm\]\]", part),
    ("COMMAND_TEXT", "The size of what is typed, `text-body`.", "calm", CSS, r"--text-body: ([\d.]+)rem;", rem),
    ("COMMAND_LIST", "Around the rows.", "calm", COMMAND_TSX, r"not-empty:p-(\d+)\"", step),
    ("COMMAND_ROW", "The line of a row's words, at least.", "calm", UI + "picker-row-content.tsx", r"flex min-h-(\d+) items-center", step),
    ("COMMAND_ROW_HIGH", "Over and under it.", "calm", COMMAND_TSX, r"\"rounded-lg py-([\d.]+) ", step),
    ("COMMAND_ROW_SIDE", "Left and right in a row, and of a heading.", "calm", COMPLETE, r"rounded-\(--control-radius\) px-(\d+) py-1 text-body", step),
    ("COMMAND_GAP", "Between its sign, its words and what is at its end.", "calm", UI + "picker-row-content.tsx", r"gap-x-(\d+)\"", step),
    ("COMMAND_LINE", "How high a line of its words is.", "calm", CSS, r"--text-body--line-height: ([\d.]+)rem;", rem),
    ("COMMAND_SECOND", "The size of the words under them, `text-xs`.", "tailwind", "theme.css", r"--text-xs: ([\d.]+)rem;", rem),
    ("COMMAND_SECOND_LINE", "How high a line of those is.", "tailwind", "theme.css", r"--text-xs--line-height: calc\(([\d.]+) / ", rem),
    ("COMMAND_LIT", "How much of the words' colour the marked row has as its ground.", "calm", CSS, r"(?s)--contrast-command-highlight: color-mix\(\s*in srgb,\s*color-mix\(in srgb, var\(--contrast-foreground\) (\d+)%", part),
    ("COMMAND_HEAD", "Over and under the heading of some rows.", "calm", COMPLETE, r"GROUP_LABEL_CLASS_NAME = \"px-\d+ py-([\d.]+) ", step),
    ("COMMAND_HEAD_TEXT", "Its size, `text-meta`.", "calm", CSS, r"--text-meta: ([\d.]+)rem;", rem),
    ("COMMAND_HEAD_LINE", "How high a line of it is.", "calm", CSS, r"--text-meta--line-height: ([\d.]+)rem;", rem),
    ("COMMAND_APART", "Between the rows of one heading and the next heading.", "calm", COMPLETE, r"\[\[role=group\]\+&\]:mt-([\d.]+)\"", step),
    ("COMMAND_NONE", "Over and under the words in place of the rows.", "calm", SIDE + "CommandPaletteResults.tsx", r"\"py-(\d+) text-center text-sm", step),
    ("COMMAND_FOOT_SIDE", "Left and right in the foot.", "calm", CSS, r"--command-content-inset: ([\d.]+)rem;", rem),
    ("COMMAND_FOOT_HIGH", "Over and under what is in it.", "calm", COMMAND_TSX, r"px-\[var\(--command-content-inset\)\] py-([\d.]+) ", step),
    ("COMMAND_FOOT_TEXT", "The words beside its keys.", "tailwind", "theme.css", r"--text-sm: ([\d.]+)rem;", rem),
    ("COMMAND_FOOT_LINE_HIGH", "How high a line in it is.", "tailwind", "theme.css", r"--text-sm--line-height: calc\(([\d.]+) / ", rem),
    ("COMMAND_FOOT_GROUND", "How much of the words' colour its ground has.", "calm", COMMAND_TSX, r"bg-foreground/\[([\d.]+)\] px-", same),
    ("COMMAND_FOOT_EDGE", "And the line over it.", "calm", COMMAND_TSX, r"border-t border-foreground/\[([\d.]+)\]", same),
]
