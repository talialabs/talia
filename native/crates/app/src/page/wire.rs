//! What the app and its page worker say to each other over the worker's standard input and output:
//! a JSON head and, for a page's text and files and for pixels, a body, as with the PDF worker.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::ops::Range;

use serde_json::{Value, json};
use talia_native_page::{Beside, Bytes, Input, Look, Scroller, Size, TALLEST, Told};

use crate::pdf::wire::{receive, send};

/// How many of the screen's rows one piece of a page's picture has; the last one may have fewer.
pub const STRIP: u32 = 512;
/// No page is painted wider than this, in the screen's pixels, nor taller.
const LARGEST: (u32, u32) = (8_192, TALLEST);

/// What the app asks. Every page has a number of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open {
        page: u64,
        html: String,
        look: Look,
        size: Size,
        /// Of a page that is a file: what lies beside it.
        beside: Option<Beside>,
    },
    Close {
        page: u64,
    },
    Resize {
        page: u64,
        size: Size,
    },
    /// The strips the app wants to hold. Those it held and are not in it are gone.
    Hold {
        page: u64,
        strips: Range<u32>,
    },
    Act {
        page: u64,
        input: Input,
    },
}

impl Ask {
    #[must_use]
    pub fn page(&self) -> u64 {
        match self {
            Self::Open { page, .. }
            | Self::Close { page }
            | Self::Resize { page, .. }
            | Self::Hold { page, .. }
            | Self::Act { page, .. } => *page,
        }
    }
}

/// What the worker says.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// It is done with one more of the questions.
    Done,
    /// What it does from now on is for this page, until it names another one or rests.
    At {
        page: u64,
    },
    /// Nothing is left to do until the next question or a page's next timer.
    Rest,
    /// How large a page is now, in the screen's pixels, and what in it scrolls by itself.
    Laid {
        page: u64,
        size: (u32, u32),
        scrollers: Vec<Scroller>,
    },
    /// The pixels of one strip of a page, four bytes each.
    Drawn {
        page: u64,
        strip: u32,
        size: (u32, u32),
        rgba: Vec<u8>,
    },
    Told {
        page: u64,
        told: Told,
    },
    /// Something in the page is not shown as a browser would show it.
    Lacks {
        page: u64,
        why: String,
    },
    /// A page that is a file is not opened yet: these lie beside it, and it asked for them.
    Wants {
        page: u64,
        files: Vec<String>,
    },
    /// The page cannot be shown here.
    Refused {
        page: u64,
        why: String,
    },
}

/// The longest a page is quoted in [`Said::Lacks`].
pub const LONGEST_WHY: usize = 160;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn part<T: serde::de::DeserializeOwned>(value: &Value) -> io::Result<T> {
    T::deserialize(value).map_err(io::Error::other)
}

impl Ask {
    /// # Errors
    /// When the worker is gone.
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Open {
                page,
                html,
                look,
                size,
                beside,
            } => {
                let mut head = json!({"open": page, "dark": look.dark, "look": look.variables,
                    "size": size});
                let Some(beside) = beside else {
                    return send(to, &head, html.as_bytes());
                };
                // The files follow the page, each as long as is said here.
                let long = |bytes: &Option<Bytes>| bytes.as_ref().map(Bytes::len);
                let files = beside.files.iter();
                let files: Vec<_> = files.map(|(name, bytes)| (name, long(bytes))).collect();
                head["beside"] = json!({"files": files, "all": beside.is_all, "html": html.len(),
                    "chapter": beside.chapter});
                let bytes = beside.files.values().flatten();
                let mut body = html.clone().into_bytes();
                bytes.for_each(|bytes| body.extend_from_slice(bytes));
                send(to, &head, &body)
            }
            Self::Close { page } => send(to, &json!({"close": page}), &[]),
            Self::Resize { page, size } => send(to, &json!({"resize": page, "size": size}), &[]),
            Self::Hold { page, strips } => {
                let head = json!({"hold": page, "from": strips.start, "to": strips.end});
                send(to, &head, &[])
            }
            Self::Act { page, input } => send(to, &json!({"act": page, "input": input}), &[]),
        }
    }

    /// # Errors
    /// When the app is gone.
    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let (head, mut body) = receive(from)?;
        let number = |name: &str| head[name].as_u64();
        if let Some(page) = number("open") {
            let beside = match &head["beside"] {
                Value::Null => None,
                said => {
                    let html: usize = part(&said["html"])?;
                    let mut rest = Bytes::from(body.split_off(html.min(body.len())));
                    let named: Vec<(String, Option<usize>)> = part(&said["files"])?;
                    let mut files = BTreeMap::new();
                    for (name, long) in named {
                        if long.is_some_and(|long| long > rest.len()) {
                            return Err(invalid());
                        }
                        files.insert(name, long.map(|long| rest.split_to(long)));
                    }
                    let is_all = said["all"] == true;
                    let chapter = part(&said["chapter"])?;
                    Some(Beside {
                        files,
                        is_all,
                        chapter,
                    })
                }
            };
            return Ok(Self::Open {
                page,
                html: String::from_utf8(body).map_err(io::Error::other)?,
                look: Look {
                    dark: head["dark"] == true,
                    variables: part(&head["look"])?,
                },
                size: part(&head["size"])?,
                beside,
            });
        }
        if let Some(page) = number("close") {
            return Ok(Self::Close { page });
        }
        if let Some(page) = number("resize") {
            let size = part(&head["size"])?;
            return Ok(Self::Resize { page, size });
        }
        if let Some(page) = number("hold") {
            let strips = part(&head["from"])?..part(&head["to"])?;
            return Ok(Self::Hold { page, strips });
        }
        let page = number("act").ok_or_else(invalid)?;
        let input = part(&head["input"])?;
        Ok(Self::Act { page, input })
    }
}

impl Said {
    /// # Errors
    /// When the app is gone.
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Done => send(to, &json!({"done": true}), &[]),
            Self::At { page } => send(to, &json!({"at": page}), &[]),
            Self::Rest => send(to, &json!({"rest": true}), &[]),
            Self::Laid {
                page,
                size,
                scrollers,
            } => {
                let head = json!({"laid": page, "size": size, "scrollers": scrollers});
                send(to, &head, &[])
            }
            Self::Drawn {
                page,
                strip,
                size,
                rgba,
            } => send(
                to,
                &json!({"drawn": page, "strip": strip, "size": size}),
                rgba,
            ),
            Self::Told { page, told } => send(to, &json!({"told": page, "what": told}), &[]),
            Self::Lacks { page, why } => send(to, &json!({"lacks": page, "why": why}), &[]),
            Self::Wants { page, files } => send(to, &json!({"wants": page, "files": files}), &[]),
            Self::Refused { page, why } => send(to, &json!({"refused": page, "why": why}), &[]),
        }
    }

    /// The worker runs pages nobody vouches for: what it says is checked.
    ///
    /// # Errors
    /// When the worker is gone or says what no worker says.
    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let (head, body) = receive(from)?;
        let number = |name: &str| head[name].as_u64();
        let within = |size: (u32, u32), tall: u32| {
            size.0 > 0 && size.1 > 0 && size.0 <= LARGEST.0 && size.1 <= tall
        };
        if let Some(page) = number("drawn") {
            let size: (u32, u32) = part(&head["size"])?;
            let bytes = u64::from(size.0) * u64::from(size.1) * 4;
            if !within(size, STRIP) || bytes != body.len() as u64 {
                return Err(invalid());
            }
            return Ok(Self::Drawn {
                page,
                strip: part(&head["strip"])?,
                size,
                rgba: body,
            });
        }
        if let Some(page) = number("laid") {
            let size = part(&head["size"])?;
            if !within(size, LARGEST.1) {
                return Err(invalid());
            }
            let scrollers = part(&head["scrollers"])?;
            return Ok(Self::Laid {
                page,
                size,
                scrollers,
            });
        }
        if let Some(page) = number("at") {
            return Ok(Self::At { page });
        }
        if let Some(page) = number("told") {
            let told = part(&head["what"])?;
            return Ok(Self::Told { page, told });
        }
        if let Some(page) = number("lacks") {
            let why = part(&head["why"])?;
            return Ok(Self::Lacks { page, why });
        }
        if let Some(page) = number("wants") {
            let files = part(&head["files"])?;
            return Ok(Self::Wants { page, files });
        }
        if let Some(page) = number("refused") {
            let why = part(&head["why"])?;
            return Ok(Self::Refused { page, why });
        }
        if head["rest"] == true {
            return Ok(Self::Rest);
        }
        (head["done"] == true)
            .then_some(Self::Done)
            .ok_or_else(invalid)
    }
}

#[cfg(test)]
mod tests {
    use talia_native_page::{Chapter, Mouse};

    use super::*;

    #[test]
    fn what_is_sent_arrives() {
        let size = Size {
            width: 727.5,
            scale: 1.25,
        };
        let asks = [
            Ask::Open {
                page: 1,
                html: "<p title=\"ä\">".into(),
                look: Look {
                    dark: true,
                    variables: "--a:\"b\"".into(),
                },
                size,
                beside: None,
            },
            Ask::Open {
                page: 1,
                html: "<p>ä".into(),
                look: Look::default(),
                size,
                beside: Some(Beside {
                    files: BTreeMap::from([
                        ("a.css".into(), Some(Bytes::from_static(b"p{}"))),
                        ("b.js".into(), None),
                        ("c/d.png".into(), Some(Bytes::from_static(&[0, 255]))),
                    ]),
                    is_all: true,
                    chapter: Some(Chapter {
                        address: "text/one.xhtml".into(),
                        is_plain: true,
                        ..Chapter::default()
                    }),
                }),
            },
            Ask::Resize { page: 2, size },
            Ask::Hold {
                page: 3,
                strips: 1..4,
            },
            Ask::Act {
                page: 4,
                input: Input::Down(Mouse::default(), 2),
            },
            Ask::Close { page: 5 },
        ];
        for ask in asks {
            let mut pipe = Vec::new();
            ask.send(&mut pipe).expect("writes");
            assert_eq!(Ask::receive(&mut pipe.as_slice()).expect("reads"), ask);
        }
        let answers = [
            Said::Done,
            Said::At { page: 6 },
            Said::Rest,
            Said::Laid {
                page: 1,
                size: (4, 9_000),
                scrollers: vec![Scroller {
                    place: [0.0, 1.5, 2.0, 3.0],
                    room: [0.0, 0.0, 0.0, 9.0],
                }],
            },
            Said::Drawn {
                page: 2,
                strip: 3,
                size: (2, 1),
                rgba: vec![7; 8],
            },
            Said::Told {
                page: 3,
                told: Told::Hint(None),
            },
            Said::Lacks {
                page: 4,
                why: "it has a <video>".into(),
            },
            Said::Wants {
                page: 4,
                files: vec!["a.css".into()],
            },
            Said::Refused {
                page: 4,
                why: "it has a <canvas>".into(),
            },
        ];
        for said in answers {
            let mut pipe = Vec::new();
            said.send(&mut pipe).expect("writes");
            assert_eq!(Said::receive(&mut pipe.as_slice()).expect("reads"), said);
        }
    }

    #[test]
    fn pixels_that_are_not_what_their_size_says_are_refused() {
        for (size, bytes) in [((9, 9), 4), ((0, 0), 0), ((1, STRIP + 1), 4 * 513)] {
            let wrong = Said::Drawn {
                page: 0,
                strip: 0,
                size,
                rgba: vec![0; bytes],
            };
            let mut pipe = Vec::new();
            wrong.send(&mut pipe).expect("writes");
            assert!(Said::receive(&mut pipe.as_slice()).is_err(), "{size:?}");
        }
    }
}
