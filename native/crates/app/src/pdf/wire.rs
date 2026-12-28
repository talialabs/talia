//! What the app and its worker for a PDF, a presentation or a document say to each other over the worker's standard input and output:
//! a JSON head and, for bytes and pixels, a body, each with its length before it.

use std::io::{self, Read, Write};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_office::Refused;
use talia_native_office::document::MAX_PAGES;
use talia_native_office::slides::{MAX_SLIDES, Slide};

/// The largest head and body either side takes.
const LARGEST_HEAD: usize = 16 * 1024 * 1024;
const LARGEST_BODY: usize = 128 * 1024 * 1024;
/// No worker draws a longer side; a larger picture could be more than the window can show.
const LARGEST_SIDE: u32 = 8_192;

/// One line of a page's text: what it says, where each of its characters begins (and the last
/// ends) and how high it is, in points from the page's top left corner.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    /// Ends with "\n" when the line does.
    pub text: String,
    /// One more than the characters before the line end.
    pub xs: Vec<f32>,
    pub top: f32,
    pub bottom: f32,
}

/// What the app asks.
#[derive(Clone, PartialEq)]
pub enum Ask {
    /// The file, the first time; again without it when a password was wanted.
    Open {
        password: String,
        bytes: Arc<Vec<u8>>,
    },
    Draw {
        page: usize,
        scale: f32,
    },
    Text {
        page: usize,
    },
}

/// Without the password, and with only the length of the file.
impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open { bytes, .. } => f
                .debug_struct("Open")
                .field("bytes", &bytes.len())
                .finish_non_exhaustive(),
            Self::Draw { page, scale } => f
                .debug_struct("Draw")
                .field("page", page)
                .field("scale", scale)
                .finish(),
            Self::Text { page } => f.debug_struct("Text").field("page", page).finish(),
        }
    }
}

/// What the worker answers, one to each question.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The sizes of the first pages in points, and how many there are in all.
    Pages {
        sizes: Vec<(f32, f32)>,
        total: usize,
    },
    /// A password is wanted, or the one given is not it.
    Locked,
    /// It is no PDF that can be read.
    Broken,
    /// It is a presentation: how large each slide is, in points, and what else is known of it.
    Slides {
        size: [f32; 2],
        slides: Vec<Slide>,
    },
    /// It is a document: the sizes of its first pages in points, how many there are in all, and
    /// whether the end of it was left out.
    Document {
        sizes: Vec<[f32; 2]>,
        total: usize,
        is_cut: bool,
    },
    /// It is no presentation or document that can be shown.
    Refused(Refused),
    /// A page's pixels, four bytes each.
    Drawn {
        page: usize,
        scale: f32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Text {
        page: usize,
        runs: Vec<Run>,
    },
    /// This page could not be drawn, or with `text` not be read.
    Failed {
        page: usize,
        text: bool,
    },
}

pub(crate) fn send(to: &mut impl Write, head: &Value, body: &[u8]) -> io::Result<()> {
    let head = talia_json::stringify(head);
    let length = |part: &[u8]| u32::try_from(part.len()).map_err(io::Error::other);
    to.write_all(&length(head.as_bytes())?.to_le_bytes())?;
    to.write_all(&length(body)?.to_le_bytes())?;
    to.write_all(head.as_bytes())?;
    to.write_all(body)?;
    to.flush()
}

pub(crate) fn receive(from: &mut impl Read) -> io::Result<(Value, Vec<u8>)> {
    let mut lengths = [0; 8];
    from.read_exact(&mut lengths)?;
    let [a, b, c, d, e, f, g, h] = lengths;
    let head = u32::from_le_bytes([a, b, c, d]) as usize;
    let body = u32::from_le_bytes([e, f, g, h]) as usize;
    if head > LARGEST_HEAD || body > LARGEST_BODY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; head];
    from.read_exact(&mut bytes)?;
    let head = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let mut bytes = vec![0; body];
    from.read_exact(&mut bytes)?;
    Ok((head, bytes))
}

fn number(value: &Value) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "sizes on a page")]
    let number = value.as_f64().unwrap_or_default() as f32;
    if number.is_finite() { number } else { 0.0 }
}

fn index(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap_or_default()).unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

impl Ask {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Open { password, bytes } => send(to, &json!({"open": password}), bytes),
            Self::Draw { page, scale } => send(to, &json!({"draw": page, "scale": scale}), &[]),
            Self::Text { page } => send(to, &json!({"text": page}), &[]),
        }
    }

    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let (head, bytes) = receive(from)?;
        if let Some(password) = head["open"].as_str() {
            return Ok(Self::Open {
                password: password.to_owned(),
                bytes: Arc::new(bytes),
            });
        }
        if head["draw"].is_u64() {
            return Ok(Self::Draw {
                page: index(&head["draw"]),
                scale: number(&head["scale"]),
            });
        }
        if head["text"].is_u64() {
            return Ok(Self::Text {
                page: index(&head["text"]),
            });
        }
        Err(io::ErrorKind::InvalidData.into())
    }
}

impl Said {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Pages { sizes, total } => send(to, &json!({"pages": sizes, "total": total}), &[]),
            Self::Locked => send(to, &json!({"locked": true}), &[]),
            Self::Broken => send(to, &json!({"broken": true}), &[]),
            Self::Slides { size, slides } => {
                let slides: Vec<Value> = { slides.iter() }
                    .map(|slide| json!([slide.is_hidden, slide.notes]))
                    .collect();
                send(to, &json!({"slides": slides, "size": size}), &[])
            }
            Self::Document {
                sizes,
                total,
                is_cut,
            } => {
                let head = json!({"document": sizes, "total": total, "is_cut": is_cut});
                send(to, &head, &[])
            }
            Self::Refused(why) => {
                let number = Refused::ALL.iter().position(|one| one == why);
                send(to, &json!({"refused": number}), &[])
            }
            Self::Drawn {
                page,
                scale,
                width,
                height,
                rgba,
            } => send(
                to,
                &json!({"drawn": page, "scale": scale, "width": width, "height": height}),
                rgba,
            ),
            Self::Text { page, runs } => {
                let runs: Vec<Value> = (runs.iter())
                    .map(|run| json!([run.text, run.xs, run.top, run.bottom]))
                    .collect();
                send(to, &json!({"text": page, "runs": runs}), &[])
            }
            Self::Failed { page, text } => send(to, &json!({"failed": page, "text_of": text}), &[]),
        }
    }

    /// The worker reads files nobody vouches for: what it says is checked.
    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let (head, body) = receive(from)?;
        let size = |value: &Value| u32::try_from(value.as_u64().unwrap_or_default()).ok();
        if head["drawn"].is_u64() {
            let (Some(width), Some(height)) = (size(&head["width"]), size(&head["height"])) else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            let pixels = u64::from(width) * u64::from(height);
            if width.max(height) > LARGEST_SIDE
                || pixels == 0
                || pixels.checked_mul(4) != Some(body.len() as u64)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(Self::Drawn {
                page: index(&head["drawn"]),
                scale: number(&head["scale"]),
                width,
                height,
                rgba: body,
            });
        }
        if head["pages"].is_array() {
            return Ok(Self::Pages {
                sizes: (list(&head["pages"]).iter())
                    .map(|size| (number(&size[0]), number(&size[1])))
                    .collect(),
                total: index(&head["total"]),
            });
        }
        if head["slides"].is_array() {
            let slides: Vec<Slide> = { list(&head["slides"]).iter() }
                .map(|slide| Slide {
                    is_hidden: slide[0] == true,
                    notes: slide[1].as_str().unwrap_or_default().to_owned(),
                })
                .collect();
            let size = [0, 1].map(|side| number(&head["size"][side]));
            if slides.is_empty() || slides.len() > MAX_SLIDES || size.iter().any(|side| *side < 1.0)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(Self::Slides { size, slides });
        }
        if head["document"].is_array() {
            let sizes: Vec<[f32; 2]> = { list(&head["document"]).iter() }
                .map(|size| [0, 1].map(|side| number(&size[side])))
                .collect();
            let total = index(&head["total"]);
            if sizes.is_empty()
                || sizes.len() > MAX_PAGES.min(total)
                || sizes.iter().flatten().any(|side| *side < 1.0)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(Self::Document {
                sizes,
                total,
                is_cut: head["is_cut"] == true,
            });
        }
        if head["refused"].is_u64() {
            let why = Refused::ALL.get(index(&head["refused"]));
            let why = why.ok_or(io::ErrorKind::InvalidData)?;
            return Ok(Self::Refused(*why));
        }
        if head["text"].is_u64() {
            let runs = (list(&head["runs"]).iter())
                .map(|run| Run {
                    text: run[0].as_str().unwrap_or_default().to_owned(),
                    xs: list(&run[1]).iter().map(number).collect(),
                    top: number(&run[2]),
                    bottom: number(&run[3]),
                })
                .collect();
            return Ok(Self::Text {
                page: index(&head["text"]),
                runs,
            });
        }
        if head["failed"].is_u64() {
            return Ok(Self::Failed {
                page: index(&head["failed"]),
                text: head["text_of"] == true,
            });
        }
        match (head["locked"] == true, head["broken"] == true) {
            (true, _) => Ok(Self::Locked),
            (_, true) => Ok(Self::Broken),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sent_arrives_and_a_wrong_answer_is_refused() {
        let ask = Ask::Open {
            password: "p\"w".into(),
            bytes: Arc::new(vec![1, 2, 3]),
        };
        let said = format!("{ask:?}");
        assert!(!said.contains("p\"w") && !said.contains("p\\\"w"), "{said}");
        let mut pipe = Vec::new();
        ask.send(&mut pipe).expect("writes");
        assert_eq!(Ask::receive(&mut pipe.as_slice()).expect("reads"), ask);

        let said = Said::Text {
            page: 2,
            runs: vec![Run {
                text: "ab\n".into(),
                xs: vec![1.0, 2.5, 4.0],
                top: 10.0,
                bottom: 22.0,
            }],
        };
        let mut pipe = Vec::new();
        said.send(&mut pipe).expect("writes");
        assert_eq!(Said::receive(&mut pipe.as_slice()).expect("reads"), said);

        let said = Said::Failed {
            page: 1,
            text: true,
        };
        let mut pipe = Vec::new();
        said.send(&mut pipe).expect("writes");
        assert_eq!(Said::receive(&mut pipe.as_slice()).expect("reads"), said);

        // Pixels that are not what their size says, and a length no answer has.
        let wrong = Said::Drawn {
            page: 0,
            scale: 1.0,
            width: 9,
            height: 9,
            rgba: vec![0; 4],
        };
        let mut pipe = Vec::new();
        wrong.send(&mut pipe).expect("writes");
        assert!(Said::receive(&mut pipe.as_slice()).is_err());
        assert!(Said::receive(&mut [255; 16].as_slice()).is_err());
    }
}
