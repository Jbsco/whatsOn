/*******************************************************************************
 *  Shared encodes - one transcode for every viewer of a channel (#121)
 *
 *  Viewers of one channel watch the same program at the same moment, so one
 *  ffmpeg can encode for all of them. A hub reads that ffmpeg's fragmented
 *  MP4, keeps its last few fragments, and hands each viewer the header and
 *  then fragments from a recent key frame on, with times moved so that the
 *  viewer's stream starts at zero, as a stream of its own would.
 ******************************************************************************/

use axum::body::Bytes;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

/// Seconds between forced key frames in a shared encode. Each key frame
/// starts a fragment, and a viewer can join at any fragment.
pub const KEY_FRAME_SECONDS: u32 = 2;

/// Fragments kept for viewers who join or fall a little behind.
const RING_FRAGMENTS: usize = 10;

/// A new viewer starts this many fragments behind the newest one, so its
/// player has a few seconds in hand at once.
const JOIN_BEHIND: u64 = 4;

/// How long an encode with no viewers keeps running, for a viewer whose
/// player reconnects.
const IDLE_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

// ── MP4 boxes ───────────────────────────────────────────────────────────────

/// Size and kind of the box at the start of `data`, with its header length.
/// None when `data` is shorter than a header, or the size is not usable.
fn box_header(data: &[u8]) -> Option<(usize, [u8; 4], usize)> {
    if data.len() < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes(data[0..4].try_into().ok()?);
    let kind: [u8; 4] = data[4..8].try_into().ok()?;
    match size32 {
        // A box that runs to the end of its file has no place in a stream.
        0 => None,
        1 => {
            if data.len() < 16 {
                return None;
            }
            let size = u64::from_be_bytes(data[8..16].try_into().ok()?);
            (size >= 16).then_some((size as usize, kind, 16))
        }
        size if size >= 8 => Some((size as usize, kind, 8)),
        _ => None,
    }
}

/// Takes whole top-level boxes off the front of `buffer`, leaving a partial
/// one for more bytes to complete.
fn take_boxes(buffer: &mut Vec<u8>) -> Vec<([u8; 4], Bytes)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some((size, kind, _)) = box_header(&buffer[at..]) {
        if buffer.len() - at < size {
            break;
        }
        out.push((kind, Bytes::copy_from_slice(&buffer[at..at + size])));
        at += size;
    }
    buffer.drain(..at);
    out
}

/// Child boxes inside a box body: (kind, start of the child, its header
/// length, its whole size), with positions counted from the start of `body`.
fn children(body: &[u8]) -> Vec<([u8; 4], usize, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some((size, kind, header)) = box_header(&body[at..]) {
        if at + size > body.len() {
            break;
        }
        out.push((kind, at, header, size));
        at += size;
    }
    out
}

fn child<'a>(body: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(body)
        .into_iter()
        .find(|(k, ..)| k == kind)
        .map(|(_, at, header, size)| &body[at + header..at + size])
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be_u64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// What a viewer's times are moved by: the timescale of each track, and
/// which track is the picture.
#[derive(Debug, Clone, PartialEq, Default)]
struct Tracks {
    timescales: HashMap<u32, u32>,
    video: Option<u32>,
}

/// Reads track ids, timescales and the video track from a `moov` box.
fn read_tracks(moov: &[u8]) -> Tracks {
    let mut tracks = Tracks::default();
    let Some((_, _, header)) = box_header(moov) else {
        return tracks;
    };
    let body = &moov[header..];
    for (kind, at, header, size) in children(body) {
        if &kind != b"trak" {
            continue;
        }
        let trak = &body[at + header..at + size];
        // tkhd: version and flags, two times of 4 or 8 bytes, then the id.
        let id = child(trak, b"tkhd").and_then(|tkhd| {
            let version = *tkhd.first()?;
            be_u32(tkhd, if version == 1 { 20 } else { 12 })
        });
        let Some(mdia) = child(trak, b"mdia") else {
            continue;
        };
        // mdhd: version and flags, two times of 4 or 8 bytes, then the timescale.
        let timescale = child(mdia, b"mdhd").and_then(|mdhd| {
            let version = *mdhd.first()?;
            be_u32(mdhd, if version == 1 { 20 } else { 12 })
        });
        // hdlr: version and flags, four bytes of nothing, then the handler.
        let is_video = child(mdia, b"hdlr").is_some_and(|hdlr| hdlr.get(8..12) == Some(b"vide"));
        if let (Some(id), Some(timescale)) = (id, timescale) {
            tracks.timescales.insert(id, timescale);
            if is_video && tracks.video.is_none() {
                tracks.video = Some(id);
            }
        }
    }
    tracks
}

/// One `tfdt` in a `moof`: its track, where its time sits in the box, how
/// wide that time is, and the time itself.
struct DecodeTime {
    track: u32,
    at: usize,
    wide: bool,
    time: u64,
}

fn decode_times(moof: &[u8]) -> Vec<DecodeTime> {
    let mut out = Vec::new();
    let Some((_, _, header)) = box_header(moof) else {
        return out;
    };
    let body = &moof[header..];
    for (kind, at, traf_header, size) in children(body) {
        if &kind != b"traf" {
            continue;
        }
        let traf_start = header + at + traf_header;
        let traf = &moof[traf_start..header + at + size];
        // tfhd: version and flags, then the track id.
        let Some(track) = child(traf, b"tfhd").and_then(|tfhd| be_u32(tfhd, 4)) else {
            continue;
        };
        for (kind, at, tfdt_header, _) in children(traf) {
            if &kind != b"tfdt" {
                continue;
            }
            let full = traf_start + at + tfdt_header;
            let wide = moof.get(full) == Some(&1);
            let time = if wide {
                be_u64(moof, full + 4)
            } else {
                be_u32(moof, full + 4).map(u64::from)
            };
            if let Some(time) = time {
                out.push(DecodeTime {
                    track,
                    at: full + 4,
                    wide,
                    time,
                });
            }
        }
    }
    out
}

/// A copy of `moof` whose decode times are `start` seconds earlier. Each
/// track moves by that same moment in its own timescale, so sound and
/// picture keep their distance.
fn rebase(moof: &[u8], tracks: &Tracks, start: f64) -> Bytes {
    let mut out = moof.to_vec();
    for found in decode_times(moof) {
        let Some(timescale) = tracks.timescales.get(&found.track) else {
            continue;
        };
        let shift = (start * f64::from(*timescale)).round() as u64;
        let time = found.time.saturating_sub(shift);
        if found.wide {
            out[found.at..found.at + 8].copy_from_slice(&time.to_be_bytes());
        } else {
            out[found.at..found.at + 4].copy_from_slice(&(time as u32).to_be_bytes());
        }
    }
    Bytes::from(out)
}

/// When a fragment's picture starts, in seconds of the encode's own clock.
fn fragment_start(moof: &[u8], tracks: &Tracks) -> Option<f64> {
    let times = decode_times(moof);
    let pick = times
        .iter()
        .find(|t| Some(t.track) == tracks.video)
        .or(times.first())?;
    let timescale = tracks.timescales.get(&pick.track)?;
    Some(pick.time as f64 / f64::from(*timescale))
}

// ── The hub ─────────────────────────────────────────────────────────────────

struct Fragment {
    moof: Bytes,
    mdat: Bytes,
    /// Start of this fragment's picture on the encode's clock.
    start: f64,
}

#[derive(Default)]
struct Shared {
    /// `ftyp` and `moov`, once ffmpeg has written them.
    header: Option<Bytes>,
    tracks: Tracks,
    ring: VecDeque<Arc<Fragment>>,
    /// Number of the fragment at the front of `ring`.
    first: u64,
    ended: bool,
}

impl Shared {
    /// One past the number of the newest fragment.
    fn end(&self) -> u64 {
        self.first + self.ring.len() as u64
    }

    fn push(&mut self, fragment: Fragment) {
        self.ring.push_back(Arc::new(fragment));
        while self.ring.len() > RING_FRAGMENTS {
            self.ring.pop_front();
            self.first += 1;
        }
    }
}

/// One running shared encode.
pub struct Hub {
    shared: Mutex<Shared>,
    /// Told about every new fragment and about the end.
    news: watch::Sender<u64>,
    viewers: AtomicUsize,
}

/// What a viewer holds while it reads: its count in the hub.
struct Seat(Arc<Hub>);

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.viewers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Hub {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            shared: Mutex::new(Shared::default()),
            news: watch::channel(0).0,
            viewers: AtomicUsize::new(0),
        })
    }

    pub fn viewers(&self) -> usize {
        self.viewers.load(Ordering::SeqCst)
    }

    /// Takes bytes from ffmpeg and files whole boxes: header boxes first,
    /// then one fragment for each `moof` and its `mdat`.
    fn feed(&self, buffer: &mut Vec<u8>, pending: &mut Feeding, bytes: &[u8]) {
        buffer.extend_from_slice(bytes);
        for (kind, data) in take_boxes(buffer) {
            let mut shared = self.shared.lock().unwrap();
            match &kind {
                b"moof" => pending.moof = Some(data),
                b"mdat" => {
                    if let Some(moof) = pending.moof.take() {
                        let start = fragment_start(&moof, &shared.tracks).unwrap_or(0.0);
                        shared.push(Fragment {
                            moof,
                            mdat: data,
                            start,
                        });
                        let end = shared.end();
                        drop(shared);
                        self.news.send_replace(end);
                    }
                }
                _ if shared.header.is_none() => {
                    pending.header.extend_from_slice(&data);
                    if &kind == b"moov" {
                        shared.tracks = read_tracks(&data);
                        shared.header = Some(Bytes::from(std::mem::take(&mut pending.header)));
                        drop(shared);
                        self.news.send_replace(0);
                    }
                }
                // Anything else after the header (an index at the end) is
                // of no use to a viewer in the middle.
                _ => {}
            }
        }
    }

    fn end(&self) {
        self.shared.lock().unwrap().ended = true;
        self.news.send_modify(|_| {});
    }

    /// A viewer's stream: the header, then fragments from a few behind the
    /// newest, each with its times moved to start at zero. It ends when the
    /// encode ends, or when this viewer falls behind what the hub keeps.
    /// `guard` is whatever the viewer holds while it reads.
    pub fn subscribe<G: Send + 'static>(
        self: &Arc<Self>,
        guard: G,
    ) -> impl futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static {
        self.viewers.fetch_add(1, Ordering::SeqCst);
        let state = Reading {
            seat: Seat(self.clone()),
            news: self.news.subscribe(),
            next: None,
            start: 0.0,
            sent_header: false,
            queued: None,
            _guard: guard,
        };
        futures::stream::unfold(state, |mut state| async move {
            loop {
                if let Some(mdat) = state.queued.take() {
                    return Some((Ok(mdat), state));
                }
                let step = {
                    let hub = &state.seat.0;
                    let shared = hub.shared.lock().unwrap();
                    if !state.sent_header {
                        match &shared.header {
                            Some(header) => Step::Send(header.clone(), None),
                            None if shared.ended => Step::Done,
                            None => Step::Wait,
                        }
                    } else {
                        let end = shared.end();
                        // First fragment for this viewer, once there is one.
                        if state.next.is_none() && end > shared.first {
                            let from = end.saturating_sub(JOIN_BEHIND).max(shared.first);
                            state.next = Some(from);
                            state.start = shared.ring[(from - shared.first) as usize].start;
                        }
                        match state.next {
                            Some(next) if next < shared.first => Step::Done,
                            Some(next) if next < end => {
                                let fragment = shared.ring[(next - shared.first) as usize].clone();
                                let moof = rebase(&fragment.moof, &shared.tracks, state.start);
                                Step::Send(moof, Some(fragment.mdat.clone()))
                            }
                            _ if shared.ended => Step::Done,
                            _ => Step::Wait,
                        }
                    }
                };
                match step {
                    Step::Send(bytes, mdat) => {
                        if state.sent_header {
                            state.next = state.next.map(|n| n + 1);
                        }
                        state.sent_header = true;
                        state.queued = mdat;
                        return Some((Ok(bytes), state));
                    }
                    Step::Done => return None,
                    Step::Wait => {
                        if state.news.changed().await.is_err() {
                            return None;
                        }
                    }
                }
            }
        })
    }
}

/// Boxes that are still arriving.
#[derive(Default)]
struct Feeding {
    header: Vec<u8>,
    moof: Option<Bytes>,
}

struct Reading<G> {
    seat: Seat,
    news: watch::Receiver<u64>,
    /// Number of the next fragment for this viewer.
    next: Option<u64>,
    /// Start of this viewer's first fragment on the encode's clock.
    start: f64,
    sent_header: bool,
    /// A fragment's `mdat`, sent right after its `moof`.
    queued: Option<Bytes>,
    _guard: G,
}

enum Step {
    Send(Bytes, Option<Bytes>),
    Wait,
    Done,
}

/// Every shared encode that is running, by what it encodes.
#[derive(Default)]
pub struct SharedEncodes {
    hubs: Mutex<HashMap<String, Arc<Hub>>>,
}

impl SharedEncodes {
    /// The encode for `key`, if one is running.
    pub fn find(&self, key: &str) -> Option<Arc<Hub>> {
        self.hubs.lock().unwrap().get(key).cloned()
    }

    pub fn running(&self) -> usize {
        self.hubs.lock().unwrap().len()
    }

    /// Starts an encode for `key` from an ffmpeg that writes fragmented MP4
    /// to its standard output. `held` is dropped when it ends: encoder
    /// slots and the like. The encode stops by itself once it has had no
    /// viewer for IDLE_GRACE.
    pub fn start<H: Send + 'static>(
        self: &Arc<Self>,
        key: String,
        mut child: tokio::process::Child,
        held: H,
    ) -> Option<Arc<Hub>> {
        let mut stdout = child.stdout.take()?;
        let hub = Hub::new();
        self.hubs.lock().unwrap().insert(key.clone(), hub.clone());
        let encodes = self.clone();
        let feeding = hub.clone();
        tokio::spawn(async move {
            let mut buffer = Vec::new();
            let mut pending = Feeding::default();
            let mut chunk = vec![0u8; 64 * 1024];
            let mut idle_since: Option<std::time::Instant> = None;
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
            loop {
                tokio::select! {
                    read = stdout.read(&mut chunk) => match read {
                        Ok(0) | Err(_) => break,
                        Ok(n) => feeding.feed(&mut buffer, &mut pending, &chunk[..n]),
                    },
                    _ = tick.tick() => {
                        if feeding.viewers() > 0 {
                            idle_since = None;
                        } else if idle_since.get_or_insert_with(std::time::Instant::now).elapsed() > IDLE_GRACE {
                            let channel = key.split('|').next().unwrap_or_default();
                            tracing::info!("shared encode for channel '{}' has no viewers: stopping", channel);
                            break;
                        }
                    }
                }
            }
            // Out of the table first, so a new viewer starts a new encode.
            {
                let mut hubs = encodes.hubs.lock().unwrap();
                if hubs.get(&key).is_some_and(|h| Arc::ptr_eq(h, &feeding)) {
                    hubs.remove(&key);
                }
            }
            feeding.end();
            let _ = child.start_kill();
            let _ = child.wait().await;
            drop(held);
        });
        Some(hub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full(version: u8, rest: &[u8]) -> Vec<u8> {
        let mut out = vec![version, 0, 0, 0];
        out.extend_from_slice(rest);
        out
    }

    /// A `trak` with an id, a timescale and a handler.
    fn trak(id: u32, timescale: u32, handler: &[u8; 4]) -> Vec<u8> {
        let mut tkhd = vec![0u8; 8];
        tkhd.extend_from_slice(&id.to_be_bytes());
        let mut mdhd = vec![0u8; 8];
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        mdhd.extend_from_slice(&[0u8; 4]);
        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(handler);
        let mdia = [
            boxed(b"mdhd", &full(0, &mdhd)),
            boxed(b"hdlr", &full(0, &hdlr)),
        ]
        .concat();
        boxed(
            b"trak",
            &[boxed(b"tkhd", &full(0, &tkhd)), boxed(b"mdia", &mdia)].concat(),
        )
    }

    fn moov() -> Vec<u8> {
        boxed(
            b"moov",
            &[trak(1, 12288, b"vide"), trak(2, 48000, b"soun")].concat(),
        )
    }

    /// A `moof` with one `traf` for each (track, decode time, wide time).
    fn moof(times: &[(u32, u64, bool)]) -> Vec<u8> {
        let trafs: Vec<u8> = times
            .iter()
            .flat_map(|(track, time, wide)| {
                let tfhd = boxed(b"tfhd", &full(0, &track.to_be_bytes()));
                let tfdt = if *wide {
                    boxed(b"tfdt", &full(1, &time.to_be_bytes()))
                } else {
                    boxed(b"tfdt", &full(0, &(*time as u32).to_be_bytes()))
                };
                boxed(b"traf", &[tfhd, tfdt].concat())
            })
            .collect();
        boxed(
            b"moof",
            &[boxed(b"mfhd", &full(0, &[0, 0, 0, 1])), trafs].concat(),
        )
    }

    #[test]
    fn test_boxes_come_off_whole_and_a_partial_one_waits() {
        let mut buffer = [boxed(b"ftyp", b"isom"), boxed(b"moov", b"x")].concat();
        let rest = boxed(b"moof", b"0123456789");
        buffer.extend_from_slice(&rest[..7]);
        let taken = take_boxes(&mut buffer);
        assert_eq!(
            taken.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            [b"ftyp", b"moov"]
        );
        assert_eq!(buffer.len(), 7);
        buffer.extend_from_slice(&rest[7..]);
        let taken = take_boxes(&mut buffer);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].1.len(), 18);
        assert!(buffer.is_empty());
    }

    #[test]
    fn test_tracks_are_read_from_the_header() {
        let tracks = read_tracks(&moov());
        assert_eq!(tracks.video, Some(1));
        assert_eq!(tracks.timescales.get(&1), Some(&12288));
        assert_eq!(tracks.timescales.get(&2), Some(&48000));
    }

    #[test]
    fn test_rebase_moves_every_track_by_one_moment() {
        let tracks = read_tracks(&moov());
        // A fragment whose picture starts at 10 s. Its sound starts 480
        // samples, 10 ms, later, and one track has a wide time.
        let fragment = moof(&[(1, 122_880, false), (2, 480_480, true)]);
        assert_eq!(fragment_start(&fragment, &tracks), Some(10.0));

        let moved = rebase(&fragment, &tracks, 10.0);
        assert_eq!(moved.len(), fragment.len());
        let times: Vec<(u32, u64)> = decode_times(&moved)
            .iter()
            .map(|t| (t.track, t.time))
            .collect();
        // Picture at zero, and sound still 10 ms behind it.
        assert_eq!(times, [(1, 0), (2, 480)]);
    }

    async fn collect(hub: &Arc<Hub>, count: usize) -> Vec<Bytes> {
        let stream = hub.subscribe(());
        futures::pin_mut!(stream);
        let mut out = Vec::new();
        while out.len() < count {
            match stream.next().await {
                Some(Ok(bytes)) => out.push(bytes),
                _ => break,
            }
        }
        out
    }

    fn feed_all(hub: &Hub, bytes: &[u8]) {
        let mut buffer = Vec::new();
        let mut pending = Feeding::default();
        hub.feed(&mut buffer, &mut pending, bytes);
    }

    #[tokio::test]
    async fn test_a_late_viewer_gets_the_header_and_starts_at_zero() {
        let hub = Hub::new();
        let mut bytes = [boxed(b"ftyp", b"isom"), moov()].concat();
        // Eight fragments of two seconds each.
        for n in 0..8u64 {
            bytes.extend(moof(&[
                (1, n * 2 * 12288, false),
                (2, n * 2 * 48000, false),
            ]));
            bytes.extend(boxed(b"mdat", format!("fragment {n}").as_bytes()));
        }
        feed_all(&hub, &bytes);
        hub.end();

        // Header, then JOIN_BEHIND fragments as a moof and an mdat each.
        let got = collect(&hub, 64).await;
        assert_eq!(got.len(), 1 + 2 * JOIN_BEHIND as usize);
        assert_eq!(&got[0][4..8], b"ftyp");
        let first_times: Vec<u64> = decode_times(&got[1]).iter().map(|t| t.time).collect();
        assert_eq!(first_times, [0, 0]);
        assert_eq!(&got[2][8..], b"fragment 4");
        // Its second fragment follows two seconds later on its own clock.
        let second_times: Vec<u64> = decode_times(&got[3]).iter().map(|t| t.time).collect();
        assert_eq!(second_times, [2 * 12288, 2 * 48000]);
        assert_eq!(hub.viewers(), 0);
    }

    #[tokio::test]
    async fn test_viewers_are_counted_while_they_read() {
        let hub = Hub::new();
        feed_all(&hub, &[boxed(b"ftyp", b"isom"), moov()].concat());
        let stream = hub.subscribe(());
        futures::pin_mut!(stream);
        assert_eq!(hub.viewers(), 1);
        assert!(stream.next().await.is_some());
        hub.end();
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn test_a_viewer_that_falls_behind_is_let_go() {
        let hub = Hub::new();
        let mut buffer = Vec::new();
        let mut pending = Feeding::default();
        hub.feed(
            &mut buffer,
            &mut pending,
            &[boxed(b"ftyp", b"isom"), moov()].concat(),
        );
        let fragment = |n: u64| [moof(&[(1, n * 2 * 12288, false)]), boxed(b"mdat", b"x")].concat();
        hub.feed(&mut buffer, &mut pending, &fragment(0));
        let stream = hub.subscribe(());
        futures::pin_mut!(stream);
        // Header, then its first fragment.
        for _ in 0..3 {
            assert!(stream.next().await.is_some());
        }
        // The hub moves on by more than it keeps while this viewer is away.
        for n in 1..=(RING_FRAGMENTS as u64 + 3) {
            hub.feed(&mut buffer, &mut pending, &fragment(n));
        }
        assert!(stream.next().await.is_none());
    }
}
