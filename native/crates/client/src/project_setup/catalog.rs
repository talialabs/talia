//! Written by `tests/upstream/project_icons.mjs` from the web app's lists. Do not edit.

/// The sections of the icon picker.
pub const ICON_CATEGORIES: &[(&str, &[&str])] = &[
    ("Work", &["briefcase", "kanban", "list-todo", "clipboard-list", "calendar", "target", "flag", "trophy", "presentation", "chart-line", "chart-pie", "users", "message-square", "mail", "inbox", "megaphone", "handshake"]),
    ("Code", &["folder-code", "code-2", "terminal", "braces", "bug", "git-branch", "git-pull-request", "git-merge", "git-commit-horizontal", "server", "database", "cpu", "bot", "sparkles", "workflow", "blocks", "puzzle", "cloud-cog"]),
    ("Files", &["folder", "folder-open", "folder-git-2", "file", "file-text", "file-code", "files", "archive", "book-open", "notebook-pen", "bookmark", "image", "paperclip", "package"]),
    ("Status", &["circle-check", "circle-alert", "circle-dot", "clock", "hourglass", "timer", "eye", "shield-check", "lock", "flame", "zap", "star", "heart", "pin", "bell"]),
    ("Objects", &["rocket", "wrench", "cog", "lightbulb", "flask-conical", "key", "palette", "pen-tool", "camera", "music", "gamepad-2", "gift", "coffee", "shopping-bag", "brain"]),
    ("Places", &["globe-2", "cloud", "smartphone", "monitor", "layers-3", "house", "map", "compass", "plane", "leaf", "sun", "moon"]),
];

/// The sections of the emoji picker: each emoji with its name.
pub const EMOJI_CATEGORIES: &[(&str, &[(&str, &str)])] = &[
    ("Work and tech", &[("💻", "Computer"), ("🖥️", "Desktop"), ("⌨️", "Keyboard"), ("📱", "Mobile"), ("🌐", "Web"), ("🤖", "Robot"), ("🧠", "Brain"), ("⚙️", "Gear"), ("🛠️", "Tools"), ("🧪", "Test tube"), ("🗄️", "Database"), ("☁️", "Cloud"), ("📦", "Package"), ("🔒", "Lock")]),
    ("Ideas and status", &[("🚀", "Rocket"), ("✨", "Sparkles"), ("⚡", "Lightning"), ("🔥", "Fire"), ("💡", "Idea"), ("🧩", "Puzzle"), ("📊", "Chart"), ("📚", "Books")]),
    ("Fun and life", &[("🎮", "Game"), ("🎵", "Music"), ("🎬", "Movie"), ("🖼️", "Picture"), ("🛍️", "Shopping"), ("🦄", "Unicorn"), ("🐙", "Octopus"), ("🌱", "Seedling")]),
];

/// The colours of icons and monograms: its name on the wire, in words, and the values the web app
/// draws it with on light, in the picker and on dark.
pub const COLORS: &[(&str, &str, u32, u32, u32)] = &[
    ("gray", "Gray", 0x4a5565, 0x6a7282, 0x99a1af),
    ("red", "Red", 0xe7000b, 0xfb2c36, 0xff6467),
    ("orange", "Orange", 0xf54900, 0xff6900, 0xff8904),
    ("amber", "Amber", 0xe17100, 0xfe9a00, 0xffb900),
    ("yellow", "Yellow", 0xd08700, 0xf0b100, 0xfdc700),
    ("lime", "Lime", 0x5ea500, 0x7ccf00, 0x9ae600),
    ("green", "Green", 0x00a63e, 0x00c950, 0x05df72),
    ("emerald", "Emerald", 0x009966, 0x00bc7d, 0x00d492),
    ("teal", "Teal", 0x009689, 0x00bba7, 0x00d5be),
    ("cyan", "Cyan", 0x0092b8, 0x00b8db, 0x00d3f2),
    ("sky", "Sky", 0x0084d1, 0x00a6f4, 0x00bcff),
    ("blue", "Blue", 0x155dfc, 0x2b7fff, 0x51a2ff),
    ("indigo", "Indigo", 0x4f39f6, 0x615fff, 0x7c86ff),
    ("violet", "Violet", 0x7f22fe, 0x8e51ff, 0xa684ff),
    ("purple", "Purple", 0x9810fa, 0xad46ff, 0xc27aff),
    ("fuchsia", "Fuchsia", 0xc800de, 0xe12afb, 0xed6aff),
    ("pink", "Pink", 0xe60076, 0xf6339a, 0xfb64b6),
    ("rose", "Rose", 0xec003f, 0xff2056, 0xff637e),
];
