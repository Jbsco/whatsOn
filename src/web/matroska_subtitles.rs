//! One subtitle track of a Matroska file, copied through that file's index.
//!
//! Muxers such as mkvmerge index each subtitle line in Cues, with the place
//! of its block. Following those entries takes as many short reads as there
//! are lines, where a demuxer reads everything between them as well (#353).
//! Elements are copied as they are, so timing, compression and styles come
//! out as they went in.

use std::io::{self, Read, Seek, SeekFrom, Write};

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const ATTACHMENTS: u32 = 0x1941_A469;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CUE_RELATIVE_POSITION: u32 = 0xF0;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;

const SUBTITLE_TRACK: u64 = 0x11;

/// Longest element ID and size together.
const MAX_HEADER: usize = 12;
/// Bytes read at once. Lines of one scene often sit side by side.
const WINDOW: usize = 16 * 1024;
/// Largest element that is read into memory. An index takes a few MB at most.
const MAX_IN_MEMORY: u64 = 64 * 1024 * 1024;
/// Top-level elements looked at before the first cluster.
const MAX_TOP_LEVEL: usize = 64;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// An element's header: its ID, its payload size (None when unknown) and the
/// length of the header itself.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Header {
    id: u32,
    size: Option<u64>,
    len: usize,
}

/// A variable-length integer with its length marker taken out, and its
/// length. None for all data bits set, which means "unknown" in a size.
fn vint(bytes: &[u8]) -> Option<(Option<u64>, usize)> {
    let first = *bytes.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || bytes.len() < len {
        return None;
    }
    let mut value = u64::from(first) & ((1u64 << (8 - len)) - 1);
    for b in &bytes[1..len] {
        value = value << 8 | u64::from(*b);
    }
    let unknown = value == (1u64 << (7 * len)) - 1;
    Some(((!unknown).then_some(value), len))
}

fn header(bytes: &[u8]) -> Option<Header> {
    let id_len = bytes.first()?.leading_zeros() as usize + 1;
    if id_len > 4 || bytes.len() < id_len {
        return None;
    }
    let id = bytes[..id_len]
        .iter()
        .fold(0u32, |id, b| id << 8 | u32::from(*b));
    let (size, size_len) = vint(&bytes[id_len..])?;
    Some(Header {
        id,
        size,
        len: id_len + size_len,
    })
}

/// Direct children of a payload: ID, payload, and the whole element.
struct Children<'a>(&'a [u8]);

impl<'a> Iterator for Children<'a> {
    type Item = (u32, &'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let h = header(self.0)?;
        let end = h.len.checked_add(usize::try_from(h.size?).ok()?)?;
        let whole = self.0.get(..end)?;
        self.0 = &self.0[end..];
        Some((h.id, &whole[h.len..], whole))
    }
}

fn child(payload: &[u8], id: u32) -> Option<&[u8]> {
    Children(payload).find(|c| c.0 == id).map(|c| c.1)
}

fn uint(payload: &[u8]) -> u64 {
    payload
        .iter()
        .take(8)
        .fold(0, |value, b| value << 8 | u64::from(*b))
}

fn number(payload: &[u8], id: u32) -> Option<u64> {
    child(payload, id).map(uint)
}

/// Random access with the last window kept, since neighbours are read next.
struct Input<R> {
    from: R,
    start: u64,
    window: Vec<u8>,
}

impl<R: Read + Seek> Input<R> {
    fn new(from: R) -> Self {
        Self {
            from,
            start: 0,
            window: Vec::new(),
        }
    }

    /// Up to `len` bytes at `at`, fewer at the end of the file.
    fn at(&mut self, at: u64, len: usize) -> io::Result<&[u8]> {
        let inside = at >= self.start
            && at.saturating_add(len as u64) <= self.start + self.window.len() as u64;
        if !inside {
            self.from.seek(SeekFrom::Start(at))?;
            self.window.clear();
            self.start = at;
            (&mut self.from)
                .take(len.max(WINDOW) as u64)
                .read_to_end(&mut self.window)?;
        }
        let from = (at - self.start) as usize;
        let to = (from + len).min(self.window.len());
        Ok(&self.window[from..to])
    }

    fn header(&mut self, at: u64) -> io::Result<Header> {
        header(self.at(at, MAX_HEADER)?).ok_or_else(|| bad("no element here"))
    }

    /// A whole element with its header.
    fn element(&mut self, at: u64) -> io::Result<(Header, Vec<u8>)> {
        let h = self.header(at)?;
        let len = h.len as u64 + h.size.ok_or_else(|| bad("element of unknown size"))?;
        if len > MAX_IN_MEMORY {
            return Err(bad("element too large"));
        }
        let bytes = self.at(at, len as usize)?;
        if (bytes.len() as u64) < len {
            return Err(bad("element cut off"));
        }
        Ok((h, bytes.to_vec()))
    }
}

/// Where a segment's parts start, as offsets in the file.
#[derive(Default)]
struct Parts {
    info: Option<u64>,
    tracks: Option<u64>,
    attachments: Option<u64>,
    cues: Option<u64>,
}

impl Parts {
    fn note(&mut self, id: u32, at: u64) {
        let part = match id {
            INFO => &mut self.info,
            TRACKS => &mut self.tracks,
            ATTACHMENTS => &mut self.attachments,
            CUES => &mut self.cues,
            _ => return,
        };
        part.get_or_insert(at);
    }
}

/// Everything before the first cluster, and what the seek head points at.
fn find_parts<R: Read + Seek>(input: &mut Input<R>, segment: u64) -> io::Result<Parts> {
    let mut parts = Parts::default();
    let mut at = segment;
    for _ in 0..MAX_TOP_LEVEL {
        let Ok(h) = input.header(at) else { break };
        if h.id == CLUSTER {
            break;
        }
        if h.id == SEEK_HEAD {
            let (h, element) = input.element(at)?;
            for (_, seek, _) in Children(&element[h.len..]).filter(|c| c.0 == SEEK) {
                if let (Some(id), Some(position)) =
                    (number(seek, SEEK_ID), number(seek, SEEK_POSITION))
                {
                    parts.note(id as u32, segment.saturating_add(position));
                }
            }
        }
        parts.note(h.id, at);
        let Some(size) = h.size else { break };
        at = at.saturating_add(h.len as u64).saturating_add(size);
    }
    Ok(parts)
}

/// Places of a track's blocks: cluster, and offset in it. In file order, each
/// once. None when an entry does not say where its block is.
fn indexed_blocks(cues: &[u8], track: u64) -> Option<Vec<(u64, u64)>> {
    let mut blocks = Vec::new();
    for (_, point, _) in Children(cues).filter(|c| c.0 == CUE_POINT) {
        for (_, position, _) in Children(point).filter(|c| c.0 == CUE_TRACK_POSITIONS) {
            if number(position, CUE_TRACK) == Some(track) {
                blocks.push((
                    number(position, CUE_CLUSTER_POSITION)?,
                    number(position, CUE_RELATIVE_POSITION)?,
                ));
            }
        }
    }
    blocks.sort_unstable();
    blocks.dedup();
    Some(blocks)
}

/// Track number in a block's own header.
fn block_track(id: u32, payload: &[u8]) -> Option<u64> {
    let block = match id {
        SIMPLE_BLOCK => payload,
        BLOCK_GROUP => child(payload, BLOCK)?,
        _ => return None,
    };
    vint(block)?.0
}

fn write_header(out: &mut impl Write, id: u32, size: u64) -> io::Result<()> {
    let id = id.to_be_bytes();
    let skip = id.iter().take_while(|b| **b == 0).count();
    out.write_all(&id[skip..])?;
    out.write_all(&(1u64 << 56 | size).to_be_bytes())
}

/// Copy subtitle track number `nth` (counted from 0 among subtitle tracks)
/// with the file's fonts into `out`, as a Matroska file of its own.
///
/// `lines` is the line count from that file's statistics. Returns false,
/// with nothing usable in `out`, when the index does not have that many: some
/// muxers index one of several lines that start together.
pub(super) fn copy_track<R: Read + Seek, W: Write + Seek>(
    from: R,
    nth: usize,
    lines: u64,
    out: &mut W,
) -> io::Result<bool> {
    let mut input = Input::new(from);
    let (ebml, ebml_element) = input.element(0)?;
    if ebml.id != EBML {
        return Ok(false);
    }
    let segment_at = ebml_element.len() as u64;
    let segment = input.header(segment_at)?;
    if segment.id != SEGMENT {
        return Ok(false);
    }
    let segment_data = segment_at + segment.len as u64;
    let parts = find_parts(&mut input, segment_data)?;
    let (Some(info), Some(tracks), Some(cues)) = (parts.info, parts.tracks, parts.cues) else {
        return Ok(false);
    };

    let (h, tracks) = input.element(tracks)?;
    if h.id != TRACKS {
        return Ok(false);
    }
    let Some((_, entry, entry_element)) = Children(&tracks[h.len..])
        .filter(|(id, entry, _)| {
            *id == TRACK_ENTRY && number(entry, TRACK_TYPE) == Some(SUBTITLE_TRACK)
        })
        .nth(nth)
    else {
        return Ok(false);
    };
    let text = child(entry, CODEC_ID).is_some_and(|c| c.starts_with(b"S_TEXT/"));
    let Some(track) = number(entry, TRACK_NUMBER).filter(|_| text) else {
        return Ok(false);
    };

    let (h, cues) = input.element(cues)?;
    if h.id != CUES {
        return Ok(false);
    }
    let Some(blocks) = indexed_blocks(&cues[h.len..], track) else {
        return Ok(false);
    };
    if blocks.is_empty() || blocks.len() as u64 != lines {
        return Ok(false);
    }

    out.write_all(&ebml_element)?;
    let segment_start = out.stream_position()?;
    write_header(out, SEGMENT, 0)?;
    let (h, info) = input.element(info)?;
    if h.id != INFO {
        return Ok(false);
    }
    out.write_all(&info)?;
    write_header(out, TRACKS, entry_element.len() as u64)?;
    out.write_all(entry_element)?;
    if let Some(at) = parts.attachments {
        let h = input.header(at)?;
        if let (ATTACHMENTS, Some(size)) = (h.id, h.size) {
            let len = h.len as u64 + size;
            input.from.seek(SeekFrom::Start(at))?;
            if io::copy(&mut (&mut input.from).take(len), out)? < len {
                return Err(bad("attachments cut off"));
            }
        }
    }

    for group in blocks.chunk_by(|a, b| a.0 == b.0) {
        let cluster_at = segment_data.saturating_add(group[0].0);
        let cluster = input.header(cluster_at)?;
        if cluster.id != CLUSTER {
            return Err(bad("index points beside a cluster"));
        }
        let data = cluster_at + cluster.len as u64;
        let (_, _, timestamp) = Children(input.at(data, 64)?)
            .find(|c| c.0 == TIMESTAMP)
            .ok_or_else(|| bad("cluster has no timestamp"))?;
        let mut body = timestamp.to_vec();
        for (_, relative) in group {
            let (h, block) = input.element(data.saturating_add(*relative))?;
            if block_track(h.id, &block[h.len..]) != Some(track) {
                return Err(bad("index points at another track's block"));
            }
            body.extend_from_slice(&block);
        }
        write_header(out, CLUSTER, body.len() as u64)?;
        out.write_all(&body)?;
    }

    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(segment_start))?;
    let segment_header = 12;
    write_header(out, SEGMENT, end - segment_start - segment_header)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn element(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_header(&mut out, id, payload.len() as u64).unwrap();
        out.extend_from_slice(payload);
        out
    }

    fn uint_element(id: u32, value: u64) -> Vec<u8> {
        element(id, &value.to_be_bytes())
    }

    fn join(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }

    fn track(number: u64, kind: u64, codec: &str) -> Vec<u8> {
        element(
            TRACK_ENTRY,
            &join(&[
                uint_element(TRACK_NUMBER, number),
                uint_element(TRACK_TYPE, kind),
                element(CODEC_ID, codec.as_bytes()),
            ]),
        )
    }

    fn line(track: u8, offset: u8, text: &str) -> Vec<u8> {
        let mut block = vec![0x80 | track, 0, offset, 0];
        block.extend_from_slice(text.as_bytes());
        element(
            BLOCK_GROUP,
            &join(&[element(BLOCK, &block), uint_element(0x9B, 20)]),
        )
    }

    fn cue(track: u64, cluster: u64, relative: Option<u64>) -> Vec<u8> {
        let mut position = join(&[
            uint_element(CUE_TRACK, track),
            uint_element(CUE_CLUSTER_POSITION, cluster),
        ]);
        if let Some(relative) = relative {
            position.extend(uint_element(CUE_RELATIVE_POSITION, relative));
        }
        element(
            CUE_POINT,
            &join(&[
                uint_element(0xB3, 0),
                element(CUE_TRACK_POSITIONS, &position),
            ]),
        )
    }

    /// A film with a picture track (1), signs (2) and dialogue (3): two
    /// clusters, one line of signs and three of dialogue. `index` gets each
    /// dialogue line's cluster and offset and returns the cues to write.
    fn film(index: impl Fn(&[(u64, u64)]) -> Vec<Vec<u8>>) -> Vec<u8> {
        let picture = element(SIMPLE_BLOCK, &[0x81, 0, 0, 0x80, 1, 2, 3, 4]);
        let clusters: Vec<(Vec<Vec<u8>>, Vec<usize>)> = vec![
            (
                vec![
                    uint_element(TIMESTAMP, 1000),
                    picture.clone(),
                    line(3, 1, "first"),
                    line(2, 1, "a sign"),
                    line(3, 1, "second"),
                ],
                vec![2, 4],
            ),
            (
                vec![uint_element(TIMESTAMP, 9000), picture, line(3, 7, "third")],
                vec![2],
            ),
        ];
        let front = join(&[
            element(INFO, &uint_element(0x002A_D7B1, 1_000_000)),
            element(
                TRACKS,
                &join(&[
                    track(1, 1, "V_MPEG4/ISO/AVC"),
                    track(2, 0x11, "S_TEXT/ASS"),
                    track(3, 0x11, "S_TEXT/ASS"),
                ]),
            ),
            element(ATTACHMENTS, b"fonts"),
        ]);
        // A seek head has one size whatever it points at.
        let seek_head = |cues: u64| {
            element(
                SEEK_HEAD,
                &element(
                    SEEK,
                    &join(&[
                        element(SEEK_ID, &CUES.to_be_bytes()),
                        uint_element(SEEK_POSITION, cues),
                    ]),
                ),
            )
        };
        let mut body = join(&[seek_head(0), front.clone()]);
        let mut lines = Vec::new();
        for (children, dialogue) in &clusters {
            let at = body.len() as u64;
            for n in dialogue {
                lines.push((at, children[..*n].concat().len() as u64));
            }
            body.extend(element(CLUSTER, &children.concat()));
        }
        let cues_at = body.len() as u64;
        let head = seek_head(cues_at);
        body[..head.len()].copy_from_slice(&head);
        body.extend(element(CUES, &index(&lines).concat()));
        join(&[element(EBML, b"matroska"), element(SEGMENT, &body)])
    }

    fn all(lines: &[(u64, u64)]) -> Vec<Vec<u8>> {
        lines.iter().map(|(c, r)| cue(3, *c, Some(*r))).collect()
    }

    fn copy(film: &[u8], nth: usize, lines: u64) -> io::Result<Option<Vec<u8>>> {
        let mut out = Cursor::new(Vec::new());
        Ok(copy_track(Cursor::new(film), nth, lines, &mut out)?.then(|| out.into_inner()))
    }

    #[test]
    fn integers_of_every_length() {
        assert_eq!(vint(&[0x81]), Some((Some(1), 1)));
        assert_eq!(vint(&[0x40, 0x02]), Some((Some(2), 2)));
        assert_eq!(vint(&[0x01, 0, 0, 0, 0, 0, 1, 0]), Some((Some(256), 8)));
        assert_eq!(vint(&[0xFF]), Some((None, 1)), "unknown size");
        assert_eq!(vint(&[0x40]), None, "cut off");
        assert_eq!(vint(&[0x00, 1]), None, "no length marker");
        assert_eq!(vint(&[]), None);
    }

    #[test]
    fn one_track_comes_out_with_its_fonts() {
        let film = film(all);
        let out = copy(&film, 1, 3).unwrap().expect("index is complete");

        let segment = header(&out[element(EBML, b"matroska").len()..]).unwrap();
        let start = element(EBML, b"matroska").len() + segment.len;
        assert_eq!(segment.size, Some((out.len() - start) as u64));

        let body = &out[start..];
        let ids: Vec<u32> = Children(body).map(|c| c.0).collect();
        assert_eq!(ids, [INFO, TRACKS, ATTACHMENTS, CLUSTER, CLUSTER]);
        assert_eq!(
            child(body, TRACKS).unwrap(),
            track(3, 0x11, "S_TEXT/ASS"),
            "its own track entry alone"
        );
        assert_eq!(child(body, ATTACHMENTS).unwrap(), b"fonts");

        let clusters: Vec<&[u8]> = Children(body)
            .filter(|c| c.0 == CLUSTER)
            .map(|c| c.1)
            .collect();
        assert_eq!(
            clusters[0],
            join(&[
                uint_element(TIMESTAMP, 1000),
                line(3, 1, "first"),
                line(3, 1, "second")
            ])
        );
        assert_eq!(
            clusters[1],
            join(&[uint_element(TIMESTAMP, 9000), line(3, 7, "third")])
        );
    }

    #[test]
    fn incomplete_index_is_not_used() {
        let one_missing = film(|lines| all(&lines[1..]));
        assert!(copy(&one_missing, 1, 3).unwrap().is_none());

        let one_twice = film(|lines| all(&[lines[0], lines[0], lines[1]]));
        assert!(copy(&one_twice, 1, 3).unwrap().is_none());

        let no_place = film(|lines| lines.iter().map(|l| cue(3, l.0, None)).collect());
        assert!(copy(&no_place, 1, 3).unwrap().is_none());

        assert!(copy(&film(all), 0, 1).unwrap().is_none(), "signs: no cues");
        assert!(copy(&film(all), 2, 3).unwrap().is_none(), "no such track");
    }

    #[test]
    fn index_that_points_elsewhere_is_an_error() {
        let beside = film(|lines| {
            let mut wrong = lines.to_vec();
            wrong[1].1 -= line(2, 1, "a sign").len() as u64;
            all(&wrong)
        });
        assert!(copy(&beside, 1, 3).is_err(), "another track's block");

        let no_cluster = film(|lines| {
            let mut wrong = lines.to_vec();
            wrong[2].0 += 1;
            all(&wrong)
        });
        assert!(copy(&no_cluster, 1, 3).is_err());
    }

    #[test]
    fn damaged_files_give_no_track() {
        let film = film(all);
        for len in 0..film.len() {
            let kept = copy(&film[..len], 1, 3);
            assert!(
                !matches!(kept, Ok(Some(_))),
                "file cut at {len} of {} bytes",
                film.len()
            );
        }
        assert!(!matches!(copy(b"RIFF    AVI LIST", 0, 1), Ok(Some(_))));
    }
}
