//! Signs the short list has from the `refurnish` fork (`classicIcons.tsx`, MIT, Copyright (c) 2026
//! T3 Tools Inc. and Copyright (c) 2026 maria-rcks) where the app has none or another.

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

drawn! {
    WIFI_OFF r#"<path d="M1.5 1.5l13 13"/><path d="M6.25 3.25a11.5 11.5 0 0 1 9 2.5M.75 5.75a12 12 0 0 1 1.88-1.27M3.25 8.75a7.2 7.2 0 0 1 2.21-1.31M10 7.25a7.2 7.2 0 0 1 2.75 1.5M5.75 11.5a3.4 3.4 0 0 1 2.75-.82"/><circle cx="8" cy="14" r="1" fill="currentColor" stroke="none"/>"#
    PIN r#"<path d="M5.25 1h5.5a1.38 1.38 0 0 1 .25 2.74l-.5.09v3.11c0 .57.3 1.09.79 1.38l1.25.74c.59.35.96.99.96 1.68v.26a.75.75 0 0 1-.75.75h-9.5A.75.75 0 0 1 2.5 11v-.26c0-.69.37-1.33.96-1.68l1.25-.74c.49-.29.79-.81.79-1.38V3.83L5 3.74A1.38 1.38 0 0 1 5.25 1ZM8 11.75v3.5"/>"#
    PIN_OFF r#"<path d="M1.5 1.5l13 13"/><path d="M5.25 1h5.5a1.38 1.38 0 0 1 .25 2.74l-.5.09v3.11c0 .57.3 1.09.79 1.38l1.25.74M5.15 7.94l-1.69 1.12c-.59.35-.96.99-.96 1.68v.26c0 .41.34.75.75.75h5.5M8 11.75v3.5"/>"#
}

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
