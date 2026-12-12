//! Opaque keyset cursors for paginated API collections (#120).
//!
//! Every encoded cursor carries a truncated SHA-256 integrity tag so any
//! single-character tampering is rejected with [`InvalidCursor`].

use aws_lc_rs::digest;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("cursor is not valid")]
pub struct InvalidCursor;

/// Checksum tag length in bytes (8 bytes = 64 bits).
const TAG_LEN: usize = 8;

fn tag(payload: &[u8]) -> [u8; TAG_LEN] {
    let hash = digest::digest(&digest::SHA256, payload);
    let mut out = [0u8; TAG_LEN];
    out.copy_from_slice(&hash.as_ref()[..TAG_LEN]);
    out
}

fn encode_checked(payload: &str) -> String {
    let bytes = payload.as_bytes();
    let t = tag(bytes);
    let mut buf = Vec::with_capacity(TAG_LEN + bytes.len());
    buf.extend_from_slice(&t);
    buf.extend_from_slice(bytes);
    URL_SAFE_NO_PAD.encode(buf)
}

fn decode_checked(raw: &str) -> Result<String, InvalidCursor> {
    if raw.is_empty() || raw.len() > 2048 {
        return Err(InvalidCursor);
    }
    let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| InvalidCursor)?;
    if bytes.len() <= TAG_LEN {
        return Err(InvalidCursor);
    }
    let (given_tag, payload) = bytes.split_at(TAG_LEN);
    let expected = tag(payload);
    if aws_lc_rs::constant_time::verify_slices_are_equal(given_tag, &expected).is_err() {
        return Err(InvalidCursor);
    }
    String::from_utf8(payload.to_vec()).map_err(|_| InvalidCursor)
}

/// Sort direction shared by sorted list endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    Asc,
    #[default]
    Desc,
}

impl SortOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    pub fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw {
            None | Some("") | Some("desc") => Ok(Self::Desc),
            Some("asc") => Ok(Self::Asc),
            Some(_) => Err("order must be asc or desc"),
        }
    }
}

/// Standard timestamp + id keyset cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub at: DateTime<Utc>,
    pub id: Uuid,
}

impl Cursor {
    pub fn encode(&self) -> String {
        encode_checked(&format!("ts|{}|{}", self.at.timestamp_micros(), self.id))
    }

    pub fn decode(s: &str) -> Result<Self, InvalidCursor> {
        let text = decode_checked(s)?;
        let rest = text.strip_prefix("ts|").ok_or(InvalidCursor)?;
        let (micros, id) = rest.split_once('|').ok_or(InvalidCursor)?;
        let at = micros
            .parse::<i64>()
            .ok()
            .and_then(DateTime::from_timestamp_micros)
            .ok_or(InvalidCursor)?;
        let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
        Ok(Self { at, id })
    }
}

/// Text + id keyset cursor (e.g. tags ordered by `lower(name), id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextCursor {
    pub text: String,
    pub id: Uuid,
}

impl TextCursor {
    pub fn encode(&self) -> String {
        encode_checked(&format!("tx|{}|{}", self.id, self.text))
    }

    pub fn decode(s: &str) -> Result<Self, InvalidCursor> {
        let text = decode_checked(s)?;
        let rest = text.strip_prefix("tx|").ok_or(InvalidCursor)?;
        let (id, val) = rest.split_once('|').ok_or(InvalidCursor)?;
        let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
        Ok(Self {
            text: val.to_owned(),
            id,
        })
    }
}

/// Timestamp + text + id keyset cursor (e.g. deliveries and members).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimestampTextCursor {
    pub at: DateTime<Utc>,
    pub text: String,
    pub id: Uuid,
}

impl TimestampTextCursor {
    pub fn encode(&self) -> String {
        encode_checked(&format!(
            "tt|{}|{}|{}",
            self.at.timestamp_micros(),
            self.id,
            self.text
        ))
    }

    pub fn decode(s: &str) -> Result<Self, InvalidCursor> {
        let text = decode_checked(s)?;
        let rest = text.strip_prefix("tt|").ok_or(InvalidCursor)?;
        let (micros, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
        let (id, val) = rest.split_once('|').ok_or(InvalidCursor)?;
        let at = micros
            .parse::<i64>()
            .ok()
            .and_then(DateTime::from_timestamp_micros)
            .ok_or(InvalidCursor)?;
        let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
        Ok(Self {
            at,
            text: val.to_owned(),
            id,
        })
    }
}

/// Sort fields supported by `GET /api/v1/watches`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WatchSort {
    #[default]
    CreatedAt,
    Name,
    LastCheckedAt,
    NextCheckAt,
}

impl WatchSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreatedAt => "created_at",
            Self::Name => "name",
            Self::LastCheckedAt => "last_checked_at",
            Self::NextCheckAt => "next_check_at",
        }
    }

    pub fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw {
            None | Some("") | Some("created_at") => Ok(Self::CreatedAt),
            Some("name") => Ok(Self::Name),
            Some("last_checked_at") => Ok(Self::LastCheckedAt),
            Some("next_check_at") => Ok(Self::NextCheckAt),
            Some(_) => Err("sort must be created_at, name, last_checked_at or next_check_at"),
        }
    }
}

/// Keyset cursor for `GET /api/v1/watches`, bound to the sort field and order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchCursor {
    CreatedAt {
        order: SortOrder,
        at: DateTime<Utc>,
        id: Uuid,
    },
    Name {
        order: SortOrder,
        name: String,
        id: Uuid,
    },
    LastCheckedAt {
        order: SortOrder,
        at: Option<DateTime<Utc>>,
        id: Uuid,
    },
    NextCheckAt {
        order: SortOrder,
        at: DateTime<Utc>,
        id: Uuid,
    },
}

impl WatchCursor {
    pub fn encode(&self) -> String {
        match self {
            Self::CreatedAt { order, at, id } => encode_checked(&format!(
                "w|created_at|{}|{}|{}",
                order.as_str(),
                id,
                at.timestamp_micros()
            )),
            Self::Name { order, name, id } => {
                encode_checked(&format!("w|name|{}|{}|{}", order.as_str(), id, name))
            }
            Self::LastCheckedAt { order, at, id } => {
                let ts = at
                    .map(|t| t.timestamp_micros().to_string())
                    .unwrap_or_else(|| "null".to_owned());
                encode_checked(&format!(
                    "w|last_checked_at|{}|{}|{}",
                    order.as_str(),
                    id,
                    ts
                ))
            }
            Self::NextCheckAt { order, at, id } => encode_checked(&format!(
                "w|next_check_at|{}|{}|{}",
                order.as_str(),
                id,
                at.timestamp_micros()
            )),
        }
    }

    pub fn decode(
        s: &str,
        expected_sort: WatchSort,
        expected_order: SortOrder,
    ) -> Result<Self, InvalidCursor> {
        let text = decode_checked(s)?;
        let rest = text.strip_prefix("w|").ok_or(InvalidCursor)?;
        let (sort, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
        let (order, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
        let (id, val) = rest.split_once('|').ok_or(InvalidCursor)?;
        if sort != expected_sort.as_str() || order != expected_order.as_str() {
            return Err(InvalidCursor);
        }
        let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
        match expected_sort {
            WatchSort::CreatedAt => {
                let at = val
                    .parse::<i64>()
                    .ok()
                    .and_then(DateTime::from_timestamp_micros)
                    .ok_or(InvalidCursor)?;
                Ok(Self::CreatedAt {
                    order: expected_order,
                    at,
                    id,
                })
            }
            WatchSort::Name => Ok(Self::Name {
                order: expected_order,
                name: val.to_owned(),
                id,
            }),
            WatchSort::LastCheckedAt => {
                let at = if val == "null" {
                    None
                } else {
                    Some(
                        val.parse::<i64>()
                            .ok()
                            .and_then(DateTime::from_timestamp_micros)
                            .ok_or(InvalidCursor)?,
                    )
                };
                Ok(Self::LastCheckedAt {
                    order: expected_order,
                    at,
                    id,
                })
            }
            WatchSort::NextCheckAt => {
                let at = val
                    .parse::<i64>()
                    .ok()
                    .and_then(DateTime::from_timestamp_micros)
                    .ok_or(InvalidCursor)?;
                Ok(Self::NextCheckAt {
                    order: expected_order,
                    at,
                    id,
                })
            }
        }
    }
}

/// Sort fields supported by `GET /api/v1/changes` and `/watches/{id}/changes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChangeSort {
    #[default]
    CreatedAt,
    Severity,
}

impl ChangeSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreatedAt => "created_at",
            Self::Severity => "severity",
        }
    }

    pub fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw {
            None | Some("") | Some("created_at") => Ok(Self::CreatedAt),
            Some("severity") => Ok(Self::Severity),
            Some(_) => Err("sort must be created_at or severity"),
        }
    }
}

/// Keyset cursor for `GET /api/v1/changes`, bound to sort field and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeCursor {
    CreatedAt {
        order: SortOrder,
        at: DateTime<Utc>,
        id: Uuid,
    },
    Severity {
        order: SortOrder,
        rank: i32,
        at: DateTime<Utc>,
        id: Uuid,
    },
}

impl ChangeCursor {
    pub fn encode(&self) -> String {
        match self {
            Self::CreatedAt { order, at, id } => encode_checked(&format!(
                "c|created_at|{}|{}|{}",
                order.as_str(),
                at.timestamp_micros(),
                id
            )),
            Self::Severity {
                order,
                rank,
                at,
                id,
            } => encode_checked(&format!(
                "c|severity|{}|{}|{}|{}",
                order.as_str(),
                rank,
                at.timestamp_micros(),
                id
            )),
        }
    }

    pub fn decode(
        s: &str,
        expected_sort: ChangeSort,
        expected_order: SortOrder,
    ) -> Result<Self, InvalidCursor> {
        let text = decode_checked(s)?;
        let rest = text.strip_prefix("c|").ok_or(InvalidCursor)?;
        let (sort, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
        let (order, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
        if sort != expected_sort.as_str() || order != expected_order.as_str() {
            return Err(InvalidCursor);
        }
        match expected_sort {
            ChangeSort::CreatedAt => {
                let (micros, id) = rest.split_once('|').ok_or(InvalidCursor)?;
                let at = micros
                    .parse::<i64>()
                    .ok()
                    .and_then(DateTime::from_timestamp_micros)
                    .ok_or(InvalidCursor)?;
                let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
                Ok(Self::CreatedAt {
                    order: expected_order,
                    at,
                    id,
                })
            }
            ChangeSort::Severity => {
                let (rank, rest) = rest.split_once('|').ok_or(InvalidCursor)?;
                let (micros, id) = rest.split_once('|').ok_or(InvalidCursor)?;
                let rank: i32 = rank.parse().map_err(|_| InvalidCursor)?;
                if !(1..=5).contains(&rank) {
                    return Err(InvalidCursor);
                }
                let at = micros
                    .parse::<i64>()
                    .ok()
                    .and_then(DateTime::from_timestamp_micros)
                    .ok_or(InvalidCursor)?;
                let id = Uuid::parse_str(id).map_err(|_| InvalidCursor)?;
                Ok(Self::Severity {
                    order: expected_order,
                    rank,
                    at,
                    id,
                })
            }
        }
    }
}

/// One page of keyset results.
#[derive(Debug)]
pub struct Page<T, C = Cursor> {
    pub items: Vec<T>,
    pub next_cursor: Option<C>,
}

impl<T, C> Page<T, C> {
    /// Build a page from up to `limit + 1` rows; the extra row only proves
    /// there is more.
    pub fn from_rows(mut rows: Vec<T>, limit: u32, key: impl Fn(&T) -> C) -> Self {
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = if has_more { rows.last().map(key) } else { None };
        Self {
            items: rows,
            next_cursor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let c = Cursor {
            at: DateTime::from_timestamp_micros(1_765_000_000_123_456).unwrap(),
            id: Uuid::new_v4(),
        };
        assert_eq!(Cursor::decode(&c.encode()), Ok(c));
    }

    #[test]
    fn tampered_cursors_are_rejected() {
        let valid = Cursor {
            at: Utc::now(),
            id: Uuid::nil(),
        }
        .encode();
        let mut flipped = valid.clone();
        flipped.replace_range(0..1, if valid.starts_with('A') { "B" } else { "A" });
        let mut tail_flipped = valid.clone();
        let last = tail_flipped.len() - 1;
        tail_flipped.replace_range(last.., if valid.ends_with('A') { "B" } else { "A" });
        for bad in [
            "",
            "!!!",
            "not-base64*",
            &URL_SAFE_NO_PAD.encode("123"),
            &URL_SAFE_NO_PAD.encode("abc|00000000-0000-0000-0000-000000000000"),
            &URL_SAFE_NO_PAD.encode("1|not-a-uuid"),
            &URL_SAFE_NO_PAD.encode([0xff, 0xfe]),
            &URL_SAFE_NO_PAD.encode(format!("{}|{}", i64::MAX, Uuid::nil())),
            &flipped,
            &tail_flipped,
        ] {
            assert_eq!(Cursor::decode(bad), Err(InvalidCursor), "{bad:?}");
        }
    }

    #[test]
    fn watch_and_change_cursors_enforce_sort_and_order() {
        let id = Uuid::new_v4();
        let at = DateTime::from_timestamp_micros(1_765_000_000_000_000).unwrap();
        let wc = WatchCursor::Name {
            order: SortOrder::Asc,
            name: "alpha".into(),
            id,
        };
        let enc = wc.encode();
        assert_eq!(
            WatchCursor::decode(&enc, WatchSort::Name, SortOrder::Asc),
            Ok(wc)
        );
        assert_eq!(
            WatchCursor::decode(&enc, WatchSort::Name, SortOrder::Desc),
            Err(InvalidCursor)
        );
        assert_eq!(
            WatchCursor::decode(&enc, WatchSort::CreatedAt, SortOrder::Asc),
            Err(InvalidCursor)
        );

        let cc = ChangeCursor::Severity {
            order: SortOrder::Desc,
            rank: 4,
            at,
            id,
        };
        let enc = cc.encode();
        assert_eq!(
            ChangeCursor::decode(&enc, ChangeSort::Severity, SortOrder::Desc),
            Ok(cc)
        );
        assert_eq!(
            ChangeCursor::decode(&enc, ChangeSort::CreatedAt, SortOrder::Desc),
            Err(InvalidCursor)
        );
    }

    #[test]
    fn page_sets_cursor_only_when_more_rows_exist() {
        let key = |n: &i64| Cursor {
            at: DateTime::from_timestamp_micros(*n).unwrap(),
            id: Uuid::nil(),
        };
        let page = Page::from_rows(vec![3, 2, 1], 2, key);
        assert_eq!(page.items, vec![3, 2]);
        assert_eq!(page.next_cursor.unwrap().at.timestamp_micros(), 2);

        let last = Page::from_rows(vec![3, 2], 2, key);
        assert!(last.next_cursor.is_none());
    }
}
