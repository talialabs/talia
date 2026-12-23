//! Where the floating browser stands over a chat, and how large it is
//! (`previewMiniPlayerLayout.ts`). All in the chat's own points, from its top left corner.
//!
//! The web app also keeps the player off its details card. Here the card is a column of its own
//! beside the chat, so there is only the message field to keep off.

/// Between the player and the edges of the chat.
pub const GAP: f64 = 12.0;
/// The lowest the player is made.
const LEAST_HEIGHT: f64 = 150.0;
/// The box the player takes when nobody has sized it.
const DEFAULT_BOX: (f64, f64) = (320.0, 320.0);
/// The shape of a browser's picture in the player.
pub const SOURCE: (f64, f64) = (320.0, 200.0);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The message field, which stands at the bottom of the chat.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Composer {
    pub left: f64,
    pub right: f64,
    pub height: f64,
}

/// The chat the player floats over.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub width: f64,
    pub height: f64,
    pub composer: Option<Composer>,
    /// The shape of what the player shows: [`SOURCE`] for a browser, a device's screen.
    pub source: (f64, f64),
}

/// The sides and corners the player is sized by, as which of its edges move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    North,
    South,
    West,
    East,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
}

impl Edge {
    pub const ALL: [Self; 8] = [
        Self::North,
        Self::South,
        Self::West,
        Self::East,
        Self::NorthWest,
        Self::NorthEast,
        Self::SouthWest,
        Self::SouthEast,
    ];

    fn north(self) -> bool {
        matches!(self, Self::North | Self::NorthWest | Self::NorthEast)
    }

    fn south(self) -> bool {
        matches!(self, Self::South | Self::SouthWest | Self::SouthEast)
    }

    fn west(self) -> bool {
        matches!(self, Self::West | Self::NorthWest | Self::SouthWest)
    }

    fn east(self) -> bool {
        matches!(self, Self::East | Self::NorthEast | Self::SouthEast)
    }

    /// The web app's name for it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
            Self::NorthWest => "northwest",
            Self::NorthEast => "northeast",
            Self::SouthWest => "southwest",
            Self::SouthEast => "southeast",
        }
    }
}

impl Room {
    fn over_composer(&self, left: f64, width: f64) -> Option<Composer> {
        self.composer
            .filter(|composer| left < composer.right && left + width > composer.left)
    }

    /// The lowest a player of these columns reaches.
    fn floor(&self, left: f64, width: f64) -> f64 {
        self.over_composer(left, width)
            .map_or(self.height, |composer| {
                self.height - composer.height.max(0.0)
            })
    }

    fn covers(&self, x: f64, y: f64, width: f64, height: f64) -> bool {
        y + height > self.floor(x, width) || y < 0.0
    }

    /// `clampToContainer`.
    fn inside(&self, x: f64, y: f64, width: f64, height: f64) -> (f64, f64) {
        (
            x.max(GAP).min((self.width - width - GAP).max(GAP)),
            y.max(GAP).min((self.height - height - GAP).max(GAP)),
        )
    }

    /// `clampPreviewMiniPlayerPosition`: inside the chat, and above or beside the message field.
    #[must_use]
    pub fn clamp(&self, x: f64, y: f64, width: f64, height: f64) -> (f64, f64) {
        let inside = self.inside(x, y, width, height);
        if !self.covers(inside.0, inside.1, width, height) {
            return inside;
        }
        let rows = |x: f64| {
            let y = inside.1.min(self.floor(x, width) - GAP - height).max(GAP);
            (x, y.min(self.height - GAP - height))
        };
        let fallback = rows(inside.0);
        let beside = self.over_composer(inside.0, width);
        let mut best = fallback;
        let mut distance = if self.covers(fallback.0, fallback.1, width, height) {
            f64::INFINITY
        } else {
            (fallback.1 - inside.1).abs()
        };
        for x in beside
            .into_iter()
            .flat_map(|composer| [composer.left - GAP - width, composer.right + GAP])
        {
            let candidate = rows(x);
            if self.inside(candidate.0, candidate.1, width, height).0 != x
                || self.covers(candidate.0, candidate.1, width, height)
            {
                continue;
            }
            let away = (x - inside.0).abs() + (candidate.1 - inside.1).abs();
            if away < distance {
                best = candidate;
                distance = away;
            }
        }
        best
    }

    /// `availableArea`, for a player whose columns are known or not.
    fn area(&self, columns: Option<(f64, f64)>) -> (f64, f64) {
        let height = match columns {
            Some((left, width)) => self.floor(left, width),
            None => {
                self.height
                    - self
                        .composer
                        .map_or(0.0, |composer| composer.height.max(0.0))
            }
        };
        (self.width - GAP * 2.0, height - GAP * 2.0)
    }

    /// `resolvePreviewMiniPlayerFrame`: the player as the chat has room for it now, from what was
    /// chosen. `width` and `at` are `None` while nobody has sized or moved it.
    #[must_use]
    pub fn frame(&self, width: Option<f64>, at: Option<(f64, f64)>) -> Frame {
        let columns = match (at, width) {
            (Some((x, y)), Some(width)) => Some((self.inside(x, y, width, 0.0).0, width)),
            _ => None,
        };
        let wanted = width.unwrap_or_else(|| default_width(self.source));
        let least = width.unwrap_or_else(|| least_width(self.source));
        let size = fit(self.source, wanted, self.area(columns), least);
        let place = |(w, h): (f64, f64)| {
            let (x, y) = at.unwrap_or((self.width - GAP - w, GAP));
            let (x, y) = self.clamp(x, y, w, h);
            Frame {
                x,
                y,
                width: w,
                height: h,
            }
        };
        let frame = place(size);
        if width.is_some() || !self.covers(frame.x, frame.y, size.0, size.1) {
            return frame;
        }
        let area = self.area(Some((frame.x, size.0)));
        if area.1 < LEAST_HEIGHT {
            frame
        } else {
            place(fit(self.source, size.0, area, least_width(self.source)))
        }
    }

    /// `resizePreviewMiniPlayer`: what a drag of `by` on an edge makes of `start`.
    #[must_use]
    pub fn resize(&self, start: Frame, edge: Edge, by: (f64, f64)) -> Frame {
        let (right, bottom) = (start.x + start.width, start.y + start.height);
        let floor = self.floor(start.x, start.width);
        let most = (
            if edge.west() {
                right - GAP
            } else if edge.east() {
                self.width - GAP - start.x
            } else {
                self.width - GAP * 2.0
            },
            if edge.north() {
                bottom - GAP
            } else if edge.south() {
                floor - GAP - start.y
            } else {
                floor - GAP * 2.0
            },
        );
        let wide = start.width
            + if edge.east() {
                by.0
            } else if edge.west() {
                -by.0
            } else {
                0.0
            };
        let high = start.height
            + if edge.south() {
                by.1
            } else if edge.north() {
                -by.1
            } else {
                0.0
            };
        let ratio = self.source.0 / self.source.1;
        let sideways = edge.east() || edge.west();
        let upright = edge.north() || edge.south();
        let wanted = if sideways && upright {
            (wide + high / ratio) / (1.0 + 1.0 / (ratio * ratio))
        } else if sideways {
            wide
        } else {
            high * ratio
        };
        let (width, height) = fit(
            self.source,
            wanted,
            most,
            start.width.min(least_width(self.source)),
        );
        let x = if edge.west() { right - width } else { start.x };
        let y = if edge.north() {
            bottom - height
        } else {
            start.y
        };
        let (x, y) = self.clamp(x, y, width, height);
        Frame {
            x,
            y,
            width,
            height,
        }
    }
}

fn least_width(source: (f64, f64)) -> f64 {
    LEAST_HEIGHT * source.0 / source.1
}

fn default_width(source: (f64, f64)) -> f64 {
    DEFAULT_BOX.0.min(DEFAULT_BOX.1 * source.0 / source.1)
}

/// `fitPreviewMiniPlayerWidth`: a size of the source's shape, near the width wanted.
fn fit(source: (f64, f64), wanted: f64, most: (f64, f64), least: f64) -> (f64, f64) {
    let ratio = source.0 / source.1;
    let width = wanted
        .max(least)
        .min(most.0.max(1.0))
        .min((most.1 * ratio).max(1.0));
    (width.round(), (width / ratio).round())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const EXPECTED: &str = include_str!("../tests/upstream/expected/browser_float.json");

    #[test]
    fn the_player_stands_where_the_web_app_puts_it() {
        let cases: Vec<Value> = serde_json::from_str(EXPECTED).expect("the expectations");
        assert!(cases.len() > 400, "{}", cases.len());
        let number = |value: &Value| value.as_f64().expect("a number");
        let frame = |value: &Value| Frame {
            x: number(&value["x"]),
            y: number(&value["y"]),
            width: number(&value["width"]),
            height: number(&value["height"]),
        };
        let near = |a: Frame, b: Frame| {
            [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
                .iter()
                .all(|off| off.abs() < 1e-6)
        };
        for case in &cases {
            let composer = &case["composer"];
            let room = Room {
                width: number(&case["room"][0]),
                height: number(&case["room"][1]),
                composer: composer.is_object().then(|| Composer {
                    left: number(&composer["left"]),
                    right: number(&composer["right"]),
                    height: number(&composer["height"]),
                }),
                source: (number(&case["source"][0]), number(&case["source"][1])),
            };
            let width = case["width"].as_f64();
            let at = case["at"]
                .is_array()
                .then(|| (number(&case["at"][0]), number(&case["at"][1])));
            let drawn = room.frame(width, at);
            assert!(near(drawn, frame(&case["frame"])), "{case}: {drawn:?}");
            for (edge, by, wanted) in case["resized"].as_array().into_iter().flatten().map(|one| {
                (
                    one[0].as_str().expect("an edge"),
                    (number(&one[1]), number(&one[2])),
                    frame(&one[3]),
                )
            }) {
                let edge = *Edge::ALL
                    .iter()
                    .find(|one| one.name() == edge)
                    .expect("a known edge");
                let made = room.resize(drawn, edge, by);
                assert!(near(made, wanted), "{case} {edge:?} {by:?}: {made:?}");
            }
        }
    }
}
