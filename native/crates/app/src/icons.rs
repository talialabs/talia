//! The app's own icons: strokes on a square of 16 points, in the colour of the text around them.

use rune::Icon;

macro_rules! icons {
    ($($name:ident $body:literal)*) => {$(
        pub static $name: Icon = Icon {
            name: concat!("talia-", stringify!($name)),
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    )*};
}

icons! {
    BELL r#"<path d="M4 11.25V7a4 4 0 0 1 8 0v4.25l1.25 1.25H2.75zM6.75 14.25h2.5"/>"#
    ERASER r#"<path d="M9.25 2.75l4 4-6.5 6.5h-2l-2-2a1.4 1.4 0 0 1 0-2zM6 6l4 4M6.75 13.25h6.5"/>"#
    MONITOR_UP r#"<rect x="2" y="2.75" width="12" height="8.5" rx="1.5"/><path d="M8 9V5M6 6.75L8 4.75l2 2M5.75 13.75h4.5M8 11.25v2.5"/>"#
    ZAP r#"<path d="M9 1.75L3.25 9h4L7 14.25 12.75 7h-4z"/>"#
    ARCHIVE_RESTORE r#"<rect x="2" y="2.750" width="12" height="3" rx=".75"/><path d="M3 5.750v6.250A1.25 1.25 0 0 0 4.250 13.250h1M13 5.750v6.250a1.25 1.25 0 0 1-1.25 1.250h-1M8 13.5V8.5M6 10.5l2-2 2 2"/>"#
    TRASH r#"<path d="M2.750 4.250h10.500M6 4.250v-1.5h4v1.5M4 4.250l.5 8.750a1 1 0 0 0 1 .95h5a1 1 0 0 0 1-.95l.5-8.750M6.5 7v4.25M9.5 7v4.25"/>"#
    KEYBOARD r#"<rect x="1.75" y="4" width="12.5" height="8" rx="1.5"/><path d="M4.5 6.75h.01M7 6.75h.01M9.5 6.75h.01M12 6.75h.01M5.5 9.5h5"/>"#
    SHIELD r#"<path d="M8 1.75l5 1.75v4c0 3.250-2 5.5-5 6.750-3-1.250-5-3.500-5-6.750v-4zM5.750 8l1.5 1.5 3-3"/>"#
    KEY r#"<circle cx="5.25" cy="10.75" r="2.75"/><path d="M7.25 8.750l6-6M10.750 5.250l2 2"/>"#
    ARCHIVE r#"<rect x="2" y="2.750" width="12" height="3" rx=".75"/><path d="M3 5.750v6.250A1.25 1.25 0 0 0 4.250 13.250h7.500A1.25 1.25 0 0 0 13 12V5.750M6.500 8.500h3"/>"#
    ALARM_OFF r#"<circle cx="8" cy="9" r="4.75"/><path d="M2.25 4.5l2.25-2.25M13.75 4.5L11.5 2.25M2.5 2.5l11 11"/>"#
    CLOCK r#"<circle cx="8" cy="8" r="5.75"/><path d="M8 4.75V8l2.25 1.5"/>"#
    UNDO r#"<path d="M5.75 3.25L2.75 6.25l3 3M2.75 6.25h6.5a4 4 0 0 1 0 8H7"/>"#
    ALARM r#"<circle cx="8" cy="9" r="4.75"/><path d="M8 6.5V9l1.75 1.25M2.25 4.5l2.25-2.25M13.75 4.5L11.5 2.25"/>"#
    DOWNLOAD r#"<path d="M8 2.5v7.5M4.75 6.75L8 10l3.25-3.25M3 13.5h10"/>"#
    CHART r#"<path d="M3 13.5V8.75M8 13.5V2.5M13 13.5V6"/>"#
    TRENDING_UP r#"<path d="M1.75 11.5l4-4 2.75 2.75 5.75-5.75M10.5 4.5h3.75v3.75"/>"#
    TRENDING_DOWN r#"<path d="M1.75 4.5l4 4 2.75-2.75 5.75 5.75M10.5 11.5h3.75V7.75"/>"#
    TICKET r#"<path d="M2 4.5h12v2a1.5 1.5 0 0 0 0 3v2H2v-2a1.5 1.5 0 0 0 0-3zM9.5 5v6"/>"#
    PIN r#"<path d="M6 2.5h4l-.5 4 2 2.25v1.25h-7V8.75L6.5 6.5zM8 10v3.5"/>"#
    FILE_ADDED r#"<path d="M9.5 2H4.75A1.25 1.25 0 0 0 3.5 3.25v9.5A1.25 1.25 0 0 0 4.75 14h6.5a1.25 1.25 0 0 0 1.25-1.25V5zM8 6.5v4M6 8.5h4"/>"#
    FILE_CHANGED r#"<path d="M9.5 2H4.75A1.25 1.25 0 0 0 3.5 3.25v9.5A1.25 1.25 0 0 0 4.75 14h6.5a1.25 1.25 0 0 0 1.25-1.25V5zM8 5.75v3.5M6.25 7.5h3.5M6.25 11.25h3.5"/>"#
    FILE_REMOVED r#"<path d="M9.5 2H4.75A1.25 1.25 0 0 0 3.5 3.25v9.5A1.25 1.25 0 0 0 4.75 14h6.5a1.25 1.25 0 0 0 1.25-1.25V5zM6 8.5h4"/>"#
    COLUMNS r#"<rect x="2.5" y="2.5" width="11" height="11" rx="1.75"/><path d="M8 2.5v11"/>"#
    DOTS r#"<path d="M3.5 8h.01M8 8h.01M12.5 8h.01" stroke-width="2"/>"#
    MINIMIZE r#"<path d="M9.33 6.67L14 2M13.33 6.67h-4v-4M2 14l4.67-4.67M2.67 9.33h4v4"/>"#
    BRAIN r#"<path d="M8 3.5v9M8 3.5a2 2 0 0 0-3.75.9 2 2 0 0 0-1.5 3 2.25 2.25 0 0 0 .75 3.6A2.25 2.25 0 0 0 8 12.5a2.25 2.25 0 0 0 4.5-1.5 2.25 2.25 0 0 0 .75-3.6 2 2 0 0 0-1.5-3A2 2 0 0 0 8 3.5"/>"#
    EYE r#"<path d="M1.75 8S4 3.75 8 3.75 14.25 8 14.25 8 12 12.25 8 12.25 1.75 8 1.75 8z"/><circle cx="8" cy="8" r="1.9"/>"#
    HAMMER r#"<path d="M9.5 6.5l-6.25 6.25a1.25 1.25 0 0 1-1.75-1.75L7.75 4.75M6.5 3.5l1.75-1.25c1.25-.25 2.25 0 3 .75l1 1v1.25l1.25 1.25h1l-2.75 2.75-1-1V7l-1.25-1.25H8.25L6.5 3.5z"/>"#
    SQUARE_PEN r#"<path d="M7.5 3H4a1.5 1.5 0 0 0-1.5 1.5V12A1.5 1.5 0 0 0 4 13.5h7.5A1.5 1.5 0 0 0 13 12V8.5M11.75 2.25a1.4 1.4 0 0 1 2 2L8.5 9.5l-2.75.75.75-2.75z"/>"#
    MESSAGES r#"<path d="M2.5 10.5v-7a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v4a1 1 0 0 1-1 1H5z"/><path d="M12.5 6a1 1 0 0 1 1 1v6.5L11 11.5H7a1 1 0 0 1-1-1"/>"#
    SEND r#"<path d="M8 13V3M3.75 7.25L8 3l4.25 4.25"/>"#
    ARROW_DOWN r#"<path d="M8 3v10M3.75 8.75L8 13l4.25-4.25"/>"#
    STEER r#"<path d="M10 3.75L13.25 7 10 10.25M13 7H6.5A3.75 3.75 0 0 0 2.75 10.75v1.75"/>"#
    QUEUE r#"<path d="M2.5 4h8M2.5 8h5M2.5 12h5M12 8.5v5M9.5 11h5"/>"#
    GRIP r#"<path d="M6 3.5h.01M6 8h.01M6 12.5h.01M10 3.5h.01M10 8h.01M10 12.5h.01" stroke-width="2"/>"#
    ATTACH r#"<path d="M13 7.5l-5 5a3 3 0 0 1-4.25-4.25l5.5-5.5a2 2 0 0 1 2.85 2.85L6.75 11a1 1 0 0 1-1.45-1.4l4.95-4.95"/>"#
    PICTURE r#"<rect x="2.25" y="3" width="11.5" height="10" rx="1.75"/><circle cx="6" cy="6.5" r="1"/><path d="M3 12l3.5-3.25L9 11l2-1.75 2.5 2.25"/>"#
    STOP r#"<rect x="4" y="4" width="8" height="8" rx="1.5" fill="currentColor"/>"#
    WRAP r#"<path d="M2 4h12M2 8h10a2 2 0 0 1 0 4H9.5M11 10.5L9.5 12l1.5 1.5M2 12h4.5"/>"#
    WORKFLOW r#"<rect x="2" y="2" width="5" height="5" rx="1"/><path d="M4.5 7v3a1.5 1.5 0 0 0 1.5 1.5h3"/><rect x="9" y="9" width="5" height="5" rx="1"/>"#
    CHEVRON r#"<path d="M6.25 4.25L10 8l-3.75 3.75"/>"#
    CHEVRON_LEFT r#"<path d="M9.75 4.25L6 8l3.75 3.75"/>"#
    CHEVRON_DOWN r#"<path d="M4.25 6.25L8 10l3.75-3.75"/>"#
    CHEVRON_UP r#"<path d="M4.25 9.75L8 6l3.75 3.75"/>"#
    SERVER r#"<rect x="2.25" y="2.75" width="11.5" height="4.5" rx="1.25"/><rect x="2.25" y="8.75" width="11.5" height="4.5" rx="1.25"/><path d="M4.75 5h.01M4.75 11h.01"/>"#
    TERMINAL r#"<rect x="2" y="3" width="12" height="10" rx="1.75"/><path d="M4.75 6.25L6.75 8l-2 1.75M8.5 10h2.5"/>"#
    PENCIL r#"<path d="M10.75 2.75l2.5 2.5-7.5 7.5-3.25.75.75-3.25zM9.25 4.25l2.5 2.5"/>"#
    SEARCH r#"<circle cx="7" cy="7" r="4.25"/><path d="M10.25 10.25L13.5 13.5"/>"#
    PHONE r#"<rect x="4.25" y="1.75" width="7.5" height="12.5" rx="1.5"/><path d="M7.25 11.9h1.5"/>"#
    HOUSE r#"<path d="M2.75 7.25L8 2.75l5.25 4.5v5.5a.5.5 0 0 1-.5.5h-3v-3.5h-3.5v3.5h-3a.5.5 0 0 1-.5-.5z"/>"#
    SQUARE r#"<rect x="3.25" y="3.25" width="9.5" height="9.5" rx="1.5"/>"#
    TURN r#"<path d="M3 3v3.25h3.25M3.3 6.1A5 5 0 1 1 3 8"/>"#
    CAMERA r#"<path d="M2.25 5.5a1 1 0 0 1 1-1h2L6.25 3h3.5l1 1.5h2a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-9.5a1 1 0 0 1-1-1z"/><circle cx="8" cy="8.5" r="2.25"/>"#
    POWER r#"<path d="M8 2.25v5.5M4.9 4.25a5 5 0 1 0 6.2 0"/>"#
    GLOBE r#"<circle cx="8" cy="8" r="5.75"/><path d="M2.25 8h11.5M8 2.25c3.25 3.5 3.25 8 0 11.5M8 2.25c-3.25 3.5-3.25 8 0 11.5"/>"#
    AGENT r#"<rect x="2.75" y="5" width="10.5" height="8" rx="2"/><path d="M8 5V2.75M6 8.5v1M10 8.5v1"/>"#
    TOOL r#"<path d="M9.75 5.25l3-3a3.75 3.75 0 0 1-4.9 4.9l-4.1 4.1a1.4 1.4 0 0 1-2-2l4.1-4.1a3.75 3.75 0 0 1 4.9-4.9z" transform="translate(.75 1)"/>"#
    THOUGHT r#"<path d="M5.75 11.25a4.25 4.25 0 1 1 4.5 0v1.25h-4.5zM6.5 14.25h3"/>"#
    STOPPED r#"<circle cx="8" cy="8" r="5.75"/><rect x="6" y="6" width="4" height="4" rx=".75"/>"#
    ERROR r#"<circle cx="8" cy="8" r="5.75"/><path d="M8 5v3.5M8 10.9v.1"/>"#
    NOTICE r#"<circle cx="8" cy="8" r="5.75"/><path d="M8 7.5V11M8 5.1V5"/>"#
    TODO r#"<path d="M7 4.25h6.5M7 8h6.5M7 11.75h6.5M2.5 4.25l.9.9 1.6-1.8M2.5 8l.9.9 1.6-1.8M2.5 11.75l.9.9 1.6-1.8"/>"#
    BRANCH r#"<circle cx="4.5" cy="12" r="1.5"/><circle cx="4.5" cy="4" r="1.5"/><circle cx="11.5" cy="4" r="1.5"/><path d="M4.5 5.5v5M11.5 5.5c0 3-7 1.75-7 5"/>"#
    SIDEBAR r#"<rect x="2.25" y="2.75" width="11.5" height="10.5" rx="2"/><path d="M6 2.75v10.5M10.75 6l-2 2 2 2"/>"#
    BACK r#"<path d="M13 8H3M7.25 3.75L3 8l4.25 4.25"/>"#
    FORWARD r#"<path d="M3 8h10M8.75 3.75L13 8l-4.25 4.25"/>"#
    WAITING r#"<path d="M13.75 8a5.75 5.75 0 0 1-1.35 3.7M10.88 12.98A5.75 5.75 0 0 1 7 13.66M5.13 12.98A5.75 5.75 0 0 1 2.6 9.97M2.25 8A5.75 5.75 0 0 1 3.6 4.3M5.13 3.02A5.75 5.75 0 0 1 9 2.34M10.88 3.02A5.75 5.75 0 0 1 13.4 6.03"/><circle cx="8" cy="8" r="1.25" fill="currentColor"/>"#
    HELP r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M8 1a7 7 0 1 1 0 14A7 7 0 1 1 8 1zM5.6 6.1c.1-1.35 1.05-2.2 2.45-2.2 1.35 0 2.35.85 2.35 2.05 0 .8-.4 1.3-1.05 1.75-.55.4-.75.65-.75 1.2v.3H7.2v-.45c0-.8.35-1.25 1-1.7.55-.4.8-.65.8-1.1 0-.5-.4-.85-1-.85-.65 0-1.05.4-1.1 1.05zM7.1 10.4h1.7V12H7.1z"/>"#
    USER_ALERT r#"<circle cx="6.25" cy="5" r="2.75" fill="currentColor" stroke="none"/><path d="M1.75 13.5c.35-2.6 2.150-4.25 4.5-4.25s4.150 1.65 4.5 4.25z" fill="currentColor" stroke="none"/><path d="M13 4.25v3.5M13 10.25v.15"/>"#
    RUNNING r#"<path d="M13.75 8a5.75 5.75 0 0 1-1.35 3.7M10.88 12.98A5.75 5.75 0 0 1 7 13.66M5.13 12.98A5.75 5.75 0 0 1 2.6 9.97M2.25 8A5.75 5.75 0 0 1 3.6 4.3M5.13 3.02A5.75 5.75 0 0 1 9 2.34M10.88 3.02A5.75 5.75 0 0 1 13.4 6.03"/>"#
    APPROVAL r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M8 1l5.75 2.1v4.4c0 3.5-2.4 6.3-5.75 7.5-3.35-1.2-5.75-4-5.75-7.5V3.1zM7.1 4.25h1.8v4.5H7.1zM7.1 9.9h1.8v1.8H7.1z"/>"#
    DONE r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M8 1a7 7 0 1 1 0 14A7 7 0 1 1 8 1zM11.2 5.3L7.1 9.6 4.8 7.4 3.65 8.6l3.5 3.35 5.25-5.5z"/>"#
    FAILED r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M8 1a7 7 0 1 1 0 14A7 7 0 1 1 8 1zM7.1 4h1.8v5H7.1zM7.1 10.2h1.8V12H7.1z"/>"#
    CLAUDE r#"<path d="M8 1.75v12.5M1.75 8h12.5M3.6 3.6l8.8 8.8M12.4 3.6l-8.8 8.8" stroke-width="1.5"/>"#
    FOLDER_TREE r#"<path d="M3 2.5v8.75a1 1 0 0 0 1 1h3M3 6h4M9.5 4h3.5v4H9.5zM9.5 10.25h3.5v3.5H9.5z"/>"#
    CHEVRONS_OUT r#"<path d="M5 6l3-3 3 3M5 10l3 3 3-3"/>"#
    CHEVRONS_IN r#"<path d="M5 3l3 3 3-3M5 13l3-3 3 3"/>"#
    FOLDER r#"<path d="M2.25 4.5a1.25 1.25 0 0 1 1.25-1.25h3l1.5 1.75h4.5a1.25 1.25 0 0 1 1.25 1.25v5.25a1.25 1.25 0 0 1-1.25 1.25h-9a1.25 1.25 0 0 1-1.25-1.25z"/>"#
    GAUGE r#"<path d="M3 11.75a5.75 5.75 0 1 1 10 0M8 8.75l2.5-2.5"/>"#
    INFO r#"<circle cx="8" cy="8" r="6"/><path d="M8 7.25v3.5M8 5.25v.01"/>"#
    FILTER r#"<path d="M2.25 4.5h11.5M4.5 8h7M6.75 11.5h2.5"/>"#
    COPY r#"<rect x="5.5" y="5.5" width="8.25" height="8.25" rx="1.75"/><path d="M10.5 3.25v-.1A1.15 1.15 0 0 0 9.35 2H3.25A1.25 1.25 0 0 0 2 3.25v6.1a1.15 1.15 0 0 0 1.15 1.15h.1"/>"#
    CODE r#"<path d="M5.5 4.75L2.25 8l3.25 3.25M10.5 4.75L13.75 8l-3.25 3.25"/>"#
    DIFF r#"<path d="M3.25 3.25A1.25 1.25 0 0 1 4.5 2h4.75l3.5 3.5v7.25A1.25 1.25 0 0 1 11.5 14h-7a1.25 1.25 0 0 1-1.25-1.25zM8 5.25v3.5M6.25 7h3.5M6.25 11h3.5"/>"#
    CLOUD r#"<path d="M4.75 12.5a3 3 0 0 1-.35-5.98 4 4 0 0 1 7.7 1.03 2.5 2.5 0 0 1-.35 4.95z"/>"#
    LOCK r#"<rect x="3.25" y="7" width="9.5" height="6.5" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2"/>"#
    PEN_LINE r#"<path d="M9.75 3.25l2.5 2.5-6.5 6.5-3 .5.5-3zM8.5 13.25H14"/>"#
    SHIELD_CHECK r#"<path d="M8 2.25l4.75 1.75v3.75c0 2.9-2 5-4.75 6-2.75-1-4.75-3.1-4.75-6V4zM5.75 7.75l1.6 1.6 3-3"/>"#
    SHIELD_OFF r#"<path d="M8 2.25l4.75 1.75v3.75c0 2.9-2 5-4.75 6-2.75-1-4.75-3.1-4.75-6V4zM2.25 2.25l11.5 11.5"/>"#
    GUARDED r#"<path d="M8 2.25l4.75 1.75v3.75c0 2.9-2 5-4.75 6-2.75-1-4.75-3.1-4.75-6V4z"/>"#
    CHECK r#"<path d="M3.5 8.5l3 3 6-7"/>"#
    MINUS r#"<path d="M4 8h8"/>"#
    PLAY r#"<path d="M5 3.5v9l7.25-4.5z"/>"#
    PLUS r#"<path d="M8 3.25v9.5M3.25 8h9.5"/>"#
    SCAN r#"<path d="M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3"/>"#
    CLOSE r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#
    WARNING r#"<path d="M8 3l5.75 10H2.25zM8 7v2.5M8 11.4v.1"/>"#
    QUESTION r#"<path d="M13.75 7.75a5.5 5.5 0 0 1-8 4.9L2.5 13.5l.85-3.1a5.5 5.5 0 1 1 10.4-2.65zM6.6 6.2a1.55 1.55 0 1 1 2.2 1.75c-.55.25-.8.6-.8 1.15M8 10.8v.1"/>"#
    FOLDER_PLUS r#"<path d="M2.25 4.5a1.25 1.25 0 0 1 1.25-1.25h3l1.5 1.75h4.5a1.25 1.25 0 0 1 1.25 1.25v5.25a1.25 1.25 0 0 1-1.25 1.25h-9a1.25 1.25 0 0 1-1.25-1.25zM8 7.25v3.5M6.25 9h3.5"/>"#
    FILE r#"<path d="M9.25 2.25H4.5a1 1 0 0 0-1 1v9.5a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V5.5zM9 2.5V6h3.25"/>"#
    TIMER r#"<circle cx="8" cy="9" r="4.75"/><path d="M8 9V6.5M6.25 2h3.5M8 2v2.25"/>"#
    TRENDING r#"<path d="M2 11.5l4.25-4.25 2.5 2.5L14 4.5M10 4.5h4v4"/>"#
    COMMIT r#"<circle cx="8" cy="8" r="2.5"/><path d="M2 8h3.5M10.5 8H14"/>"#
    PUSH r#"<path d="M3.5 2.75h9M8 13.25V6M4.75 9L8 5.75 11.25 9"/>"#
    PUSH_CLOUD r#"<path d="M4.5 11.5a2.75 2.75 0 0 1-.25-5.5 3.75 3.75 0 0 1 7.3-.6 3 3 0 0 1 .2 6M8 13.75V8.25M6 10l2-2 2 2"/>"#
    PULL r#"<path d="M8 2.5v7.5M4.75 7L8 10.25 11.25 7M3.5 13.25h9"/>"#
    PULL_REQUEST r#"<circle cx="4.25" cy="4" r="1.75"/><circle cx="4.25" cy="12" r="1.75"/><circle cx="11.75" cy="12" r="1.75"/><path d="M4.25 5.75v4.5M11.75 10.25V6a2 2 0 0 0-2-2H7.5M9 2.25L7.25 4 9 5.75"/>"#
    SYNC r#"<path d="M13.25 7a5.25 5.25 0 0 0-9.4-2.25M2.75 9a5.25 5.25 0 0 0 9.4 2.25M3.75 2.25v2.75H6.5M12.25 13.75V11H9.5"/>"#
    BRANCH_PLUS r#"<circle cx="4.5" cy="12" r="1.75"/><path d="M4.5 2.5v7.75M11.5 5.5c0 3.5-3 5-5.25 5.75M11.5 2v5M9 4.5h5"/>"#
    SETTINGS r#"<circle cx="8" cy="8" r="2"/><path d="M6.9 1.9h2.2l.35 1.75 1.05.6 1.7-.57 1.1 1.9-1.35 1.18v1.2l1.35 1.18-1.1 1.9-1.7-.57-1.05.6-.35 1.75H6.9l-.35-1.75-1.05-.6-1.7.57-1.1-1.9L4.05 8.6V7.4L2.7 6.22l1.1-1.9 1.7.57 1.05-.6z"/>"#
    PALETTE r#"<path d="M8 2.25a5.75 5.75 0 1 0 0 11.5c.9 0 1.25-.55 1.25-1.1 0-.7-.6-.9-.6-1.55 0-.6.5-1.1 1.1-1.1H11a2.75 2.75 0 0 0 2.75-2.75C13.75 4.4 11.200 2.25 8 2.25z"/><path d="M5 8.25v.1M6.25 5.5v.1M9.5 5v.1"/>"#
    THREADS r#"<path d="M9.75 2.75h-6a1.25 1.25 0 0 0-1.25 1.25v5.75l1.75-1.5h5.5a1.25 1.25 0 0 0 1.25-1.25V4a1.25 1.25 0 0 0-1.25-1.25zM13.5 6.5v6.75l-1.75-1.5h-4.5a1.25 1.25 0 0 1-1.25-1.25"/>"#
    QUOTE r#"<path d="M6.5 4.5H3.75a1 1 0 0 0-1 1v2.75a1 1 0 0 0 1 1H6.5V6M6.500 9.250c0 1.5-.75 2.25-2 2.5M13.25 4.5H10.5a1 1 0 0 0-1 1v2.750a1 1 0 0 0 1 1h2.75V6M13.25 9.25c0 1.5-.75 2.25-2 2.500"/>"#
    USER r#"<circle cx="8" cy="5" r="2.5"/><path d="M4 13.5a4 4 0 0 1 8 0"/>"#
    USERS r#"<circle cx="6" cy="5" r="2.5"/><path d="M2 13.5a4 4 0 0 1 8 0M10.5 2.75a2.5 2.5 0 0 1 0 4.5M11.5 9.75a4 4 0 0 1 2.5 3.75"/>"#
    BOOKMARK r#"<path d="M4.25 2.75h7.5v10.5L8 10.5l-3.75 2.75z"/>"#
    TAG r#"<path d="M2.5 7.5V3.25a.75.75 0 0 1 .75-.75H7.5l6 6-5 5z"/><circle cx="5.25" cy="5.25" r="1" fill="currentColor"/>"#
    USER_PLUS r#"<circle cx="6" cy="5" r="2.5"/><path d="M2 13.5a4 4 0 0 1 8 0M12.5 5v4M10.5 7h4"/>"#
    SMILE_PLUS r#"<path d="M13.4 7.3a5.75 5.75 0 1 1-4.7-4.7M5.5 9.5s.9 1.25 2.5 1.25 2.5-1.25 2.5-1.25M6 6h.01M10 6h.01M12.5 1.75v4M10.5 3.75h4"/>"#
    PARENT r#"<path d="M11.5 13.5V6.75a2 2 0 0 0-2-2H3.25M6 2L3.25 4.75 6 7.5"/>"#
    MERGE r#"<circle cx="4.5" cy="4" r="1.5"/><circle cx="4.5" cy="12" r="1.5"/><circle cx="11.5" cy="10" r="1.5"/><path d="M4.5 5.5v5M4.5 5.5c0 3 2.5 4.5 5.5 4.5"/>"#
    UNPLUG r#"<path d="M2 14l2.5-2.5M11.5 4.5L14 2M5 8.5l2.5 2.5-1 1a1.77 1.77 0 0 1-2.5-2.5zM11 7.5L8.5 5l1-1a1.77 1.77 0 0 1 2.5 2.5zM6 7.5l1.5-1.5M8.5 10l1.5-1.5"/>"#
    CIRCLE_DOT r#"<circle cx="8" cy="8" r="5.75"/><circle cx="8" cy="8" r="1" fill="currentColor"/>"#
    CIRCLE_CHECK r#"<circle cx="8" cy="8" r="5.75"/><path d="M5.5 8.25l1.75 1.75 3.25-3.75"/>"#
    CIRCLE_SLASH r#"<circle cx="8" cy="8" r="5.75"/><path d="M5.75 10.25l4.5-4.5"/>"#
    COMMENT r#"<path d="M13.5 10a1.25 1.25 0 0 1-1.25 1.25H5.5L2.5 14V4a1.25 1.25 0 0 1 1.25-1.25h8.5A1.25 1.25 0 0 1 13.500 4z"/>"#
    SORT r#"<path d="M5 3v10M2.5 10.5L5 13l2.500-2.500M11 13V3M8.500 5.500L11 3l2.500 2.500"/>"#
    PLUG r#"<path d="M6 2v3.500M10 2v3.500M4 5.500h8v2a4 4 0 0 1-8 0zM8 11.500V14"/>"#
    MESSAGE_PLUS r#"<path d="M2.5 3.25h11v8h-6l-3 2.5v-2.5h-2zM8 5.25v4M6 7.25h4"/>"#
    EXTERNAL r#"<path d="M9.5 2.5h4v4M13.5 2.5L7.5 8.5M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3"/>"#
    ARROW_UP_RIGHT r#"<path d="M5 11l6-6M5.5 5H11v5.5"/>"#
    LINK r#"<path d="M6.5 11.5H5a3.500 3.500 0 0 1 0-7h1.500M9.5 4.5H11a3.500 3.500 0 0 1 0 7H9.500M5.500 8h5"/>"#
    UNLINK r#"<path d="M6.5 11.5H5a3.500 3.500 0 0 1 0-7h1.500M9.5 4.5H11a3.500 3.500 0 0 1 0 7H9.500M2.500 2.500l11 11"/>"#
    FORK r#"<circle cx="8" cy="12.25" r="1.5"/><circle cx="4.25" cy="3.75" r="1.5"/><circle cx="11.75" cy="3.75" r="1.5"/><path d="M4.25 5.25v1a1.5 1.5 0 0 0 1.5 1.5h4.5a1.5 1.5 0 0 0 1.5-1.5v-1M8 7.75v3"/>"#
    RESET r#"<path d="M3 8a5 5 0 1 0 1.6-3.65M3 2.75v2.5h2.5"/>"#
    MESSAGE_SQUARE r#"<path d="M2.5 4A1.5 1.5 0 0 1 4 2.5h8A1.5 1.5 0 0 1 13.5 4v5.5A1.5 1.5 0 0 1 12 11H5.5l-3 2.5z"/>"#
    MONITOR r#"<rect x="1.75" y="2.75" width="12.5" height="8.5" rx="1.5"/><path d="M5.5 14h5M8 11.25V14"/>"#
    SUN r#"<circle cx="8" cy="8" r="2.75"/><path d="M8 1.5v1.25M8 13.25v1.25M1.5 8h1.25M13.25 8h1.25M3.4 3.4l.9.9M11.7 11.7l.9.9M12.6 3.4l-.9.9M4.3 11.7l-.9.9"/>"#
    MOON r#"<path d="M13.5 9.25A5.75 5.75 0 0 1 6.75 2.5a5.75 5.75 0 1 0 6.75 6.75z"/>"#
    PIN_OFF r#"<path d="M6 2.5h4l-.5 4 2 2.25v1.25H9.75M5.9 6.9L4.5 8.75V10H8v3.5M2.5 2.5l11 11"/>"#
    MAIL_OPEN r#"<path d="M2 6l6-3.75L14 6v6.5a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1zM2 6.5l6 3.75L14 6.5"/>"#
}
