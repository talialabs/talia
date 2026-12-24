//! Signs the short list has from the `refurnish` fork (`classicIcons.tsx`, MIT, Copyright (c) 2026
//! T3 Tools Inc. and Copyright (c) 2026 maria-rcks) where the app has none or another. The filled
//! ones it has from `@pierre/icons` 2.0.0-beta.6 (Apache-2.0, Pierre Computer Company).

use rune::Icon;

macro_rules! drawn {
    ($($name:ident $body:literal)*) => {$(
        pub(super) static $name: Icon = Icon {
            name: concat!("short-", stringify!($name)),
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    )*};
}

macro_rules! filled {
    ($($name:ident $body:literal)*) => {$(
        pub(super) static $name: Icon = Icon {
            name: concat!("short-", stringify!($name)),
            view: 16.0,
            body: concat!(r#"<g fill="currentColor">"#, $body, "</g>"),
        };
    )*};
}

drawn! {
    WIFI_OFF r#"<path d="M1.5 1.5l13 13"/><path d="M6.25 3.25a11.5 11.5 0 0 1 9 2.5M.75 5.75a12 12 0 0 1 1.88-1.27M3.25 8.75a7.2 7.2 0 0 1 2.21-1.31M10 7.25a7.2 7.2 0 0 1 2.75 1.5M5.75 11.5a3.4 3.4 0 0 1 2.75-.82"/><circle cx="8" cy="14" r="1" fill="currentColor" stroke="none"/>"#
    PIN r#"<path d="M5.25 1h5.5a1.38 1.38 0 0 1 .25 2.74l-.5.09v3.11c0 .57.3 1.09.79 1.38l1.25.74c.59.35.96.99.96 1.68v.26a.75.75 0 0 1-.75.75h-9.5A.75.75 0 0 1 2.5 11v-.26c0-.69.37-1.33.96-1.68l1.25-.74c.49-.29.79-.81.79-1.38V3.83L5 3.74A1.38 1.38 0 0 1 5.25 1ZM8 11.75v3.5"/>"#
    PIN_OFF r#"<path d="M1.5 1.5l13 13"/><path d="M5.25 1h5.5a1.38 1.38 0 0 1 .25 2.74l-.5.09v3.11c0 .57.3 1.09.79 1.38l1.25.74M5.15 7.94l-1.69 1.12c-.59.35-.96.99-.96 1.68v.26c0 .41.34.75.75.75h5.5M8 11.75v3.5"/>"#
    ALARM r#"<circle cx="8" cy="8.5" r="5.875"/><path d="M8 5.25V8.5L10 10M1 3.5 3.5 1M15 3.5 12.5 1M4 13l-1.75 2M12 13l1.75 2"/>"#
    ALARM_OFF r#"<path d="M1.5 1.5l13 13"/><path d="M5.7 3.2a6 6 0 0 1 7.9 7.85M2.45 6.4a6 6 0 0 0 7.92 7.94M12 1l2.75 2.5M4 13.25l-1.5 2"/>"#
    UNDO r#"<path d="M5.5 1.75 1.25 6l4.25 4.25M1.5 6H11a4 4 0 1 1 0 8H7.5"/>"#
}

filled! {
    CLOCK r#"<path d="M14.75 8C14.75 4.27208 11.7279 1.25 8 1.25C4.27208 1.25 1.25 4.27208 1.25 8C1.25 11.7279 4.27208 14.75 8 14.75V16C3.58172 16 0 12.4183 0 8C0 3.58172 3.58172 0 8 0C12.4183 0 16 3.58172 16 8C16 12.4183 12.4183 16 8 16V14.75C11.7279 14.75 14.75 11.7279 14.75 8Z"/><path d="M7.375 3.5C7.375 3.15482 7.65482 2.875 8 2.875C8.34518 2.875 8.625 3.15482 8.625 3.5V7.63867L11.3125 9.19043C11.6114 9.36302 11.7136 9.74599 11.541 10.0449C11.3683 10.3435 10.9863 10.4459 10.6875 10.2734L7.6875 8.54102C7.49419 8.42936 7.375 8.22325 7.375 8V3.5Z"/>"#
    CHECK r#"<path d="M13.0068 3.11635C13.2187 2.844 13.6113 2.79509 13.8837 3.00698C14.1561 3.21892 14.205 3.61151 13.9931 3.88393L6.99312 12.8839C6.8831 13.0253 6.71778 13.113 6.53902 13.1242C6.36009 13.1353 6.18433 13.0683 6.05757 12.9415L2.05757 8.94155C1.81395 8.69745 1.81368 8.30169 2.05757 8.05776C2.30165 7.81368 2.69826 7.81368 2.94234 8.05776L6.44136 11.5568L13.0068 3.11635Z"/>"#
    CLOSE r#"<path d="M11.5576 3.55757C11.8016 3.31349 12.1983 3.31349 12.4423 3.55757C12.6864 3.80165 12.6864 4.19826 12.4423 4.44234L8.88472 7.99995L12.4423 11.5576C12.6864 11.8016 12.6864 12.1983 12.4423 12.4423C12.1983 12.6864 11.8016 12.6864 11.5576 12.4423L7.99995 8.88472L4.44234 12.4423C4.19826 12.6864 3.80165 12.6864 3.55757 12.4423C3.31349 12.1983 3.31349 11.8016 3.55757 11.5576L7.11519 7.99995L3.55757 4.44234C3.31349 4.19826 3.31349 3.80165 3.55757 3.55757C3.80165 3.31349 4.19826 3.31349 4.44234 3.55757L7.99995 7.11519L11.5576 3.55757Z"/>"#
    CHEVRON_DOWN r#"<path d="M11.5576 5.55757C11.8016 5.31349 12.1983 5.31349 12.4423 5.55757C12.6864 5.80165 12.6864 6.19826 12.4423 6.44234L8.44234 10.4423C8.19826 10.6864 7.80165 10.6864 7.55757 10.4423L3.55757 6.44234C3.31349 6.19826 3.31349 5.80165 3.55757 5.55757C3.80165 5.31349 4.19826 5.31349 4.44234 5.55757L7.99995 9.11519L11.5576 5.55757Z"/>"#
    CHEVRON r#"<g transform="rotate(-90 8 8)"><path d="M11.5576 5.55757C11.8016 5.31349 12.1983 5.31349 12.4423 5.55757C12.6864 5.80165 12.6864 6.19826 12.4423 6.44234L8.44234 10.4423C8.19826 10.6864 7.80165 10.6864 7.55757 10.4423L3.55757 6.44234C3.31349 6.19826 3.31349 5.80165 3.55757 5.55757C3.80165 5.31349 4.19826 5.31349 4.44234 5.55757L7.99995 9.11519L11.5576 5.55757Z"/></g>"#
}

/// The filled alarm clock of a thread that woke. The hand is cut out of the disc.
pub(super) static WOKE: Icon = Icon {
    name: "short-woke",
    view: 24.0,
    body: r#"<g transform="translate(1.5 1.5) scale(0.875)"><path fill="currentColor" fill-rule="evenodd" d="M12 4a9 9 0 1 1 0 18a9 9 0 1 1 0-18ZM10.75 9.5V13A1.25 1.25 0 0 0 11.17 13.934L13.42 15.934A1.25 1.25 0 0 0 15.08 14.066L13.25 12.439V9.5A1.25 1.25 0 0 0 10.75 9.5Z"/><path d="M5 3 2 6m20 0-3-3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>"#,
};

/// The ring of what runs or waits, on a square of 10: its upper quarter, and the rest of it.
pub(super) static RING_TOP: Icon = Icon {
    name: "short-ring-top",
    view: 10.0,
    body: r#"<path d="M1.818 1.818A4.5 4.5 0 0 1 8.182 1.818" fill="none" stroke="currentColor" stroke-width="1"/>"#,
};
pub(super) static RING_REST: Icon = Icon {
    name: "short-ring-rest",
    view: 10.0,
    body: r#"<path d="M8.182 1.818A4.5 4.5 0 1 1 1.818 1.818" fill="none" stroke="currentColor" stroke-width="1"/>"#,
};
