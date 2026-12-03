//! Diagnostics: every resource barrier the layer records, counted by the line that
//! records it and by its kind (`VICTORY_BARRIER_CENSUS=1`, said every 10 s per frame).
//! Each barrier between two of the title's small passes makes the card drain; this says
//! which of ours are there and what they move.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::*;

static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn on() -> bool {
    *ON.get_or_init(|| std::env::var_os("VICTORY_BARRIER_CENSUS").is_some_and(|v| v == "1"))
}

/// (file, line, kind, before, after) -> barriers.
type Key = (&'static str, u32, i32, i32, i32);
static COUNTS: Mutex<Option<HashMap<Key, u64>>> = Mutex::new(None);
static CALLS: Mutex<Option<HashMap<(&'static str, u32), u64>>> = Mutex::new(None);
static SAYING: AtomicBool = AtomicBool::new(false);
static SINCE: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);

/// `list.ResourceBarrier(barriers)`, counted.
///
/// # Safety
/// As `ID3D12GraphicsCommandList::ResourceBarrier`: an open list and valid barriers.
#[track_caller]
pub(crate) unsafe fn rb(list: &ID3D12GraphicsCommandList, barriers: &[D3D12_RESOURCE_BARRIER]) {
    if on() {
        record(std::panic::Location::caller(), barriers);
    }
    // SAFETY: the caller's.
    unsafe { list.ResourceBarrier(barriers) }
}

fn record(at: &'static std::panic::Location<'static>, barriers: &[D3D12_RESOURCE_BARRIER]) {
    {
        let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        *calls.get_or_insert_default().entry((at.file(), at.line())).or_insert(0) += 1;
        let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
        let counts = counts.get_or_insert_default();
        for b in barriers {
            let (before, after) = if b.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION {
                // SAFETY: a transition barrier's union member.
                let t = unsafe { &b.Anonymous.Transition };
                (t.StateBefore.0, t.StateAfter.0)
            } else {
                (-1, -1)
            };
            *counts.entry((at.file(), at.line(), b.Type.0, before, after)).or_insert(0) += 1;
        }
    }
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let (began, frame0) = *since.get_or_insert((std::time::Instant::now(), crate::frame::current()));
    if began.elapsed() < std::time::Duration::from_secs(10) || SAYING.swap(true, Ordering::Relaxed) {
        return;
    }
    let frames = (crate::frame::current().saturating_sub(frame0)).max(1) as f64;
    *since = Some((std::time::Instant::now(), crate::frame::current()));
    drop(since);
    let counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let total: u64 = counts.values().sum();
    let ncalls: u64 = calls.values().sum();
    let mut by_line: HashMap<(&str, u32), (u64, Vec<(i32, i32, i32, u64)>)> = HashMap::new();
    for ((f, l, k, b, a), n) in counts {
        let e = by_line.entry((f, l)).or_default();
        e.0 += n;
        e.1.push((k, b, a, n));
    }
    let mut lines: Vec<_> = by_line.into_iter().collect();
    lines.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    let text: Vec<String> = lines
        .iter()
        .take(20)
        .map(|((f, l), (n, kinds))| {
            let mut kinds = kinds.clone();
            kinds.sort_by_key(|k| std::cmp::Reverse(k.3));
            let what: Vec<String> = kinds
                .iter()
                .take(3)
                .map(|(k, b, a, n)| match k {
                    0 => format!("{:.1} {b:#x}->{a:#x}", *n as f64 / frames),
                    1 => format!("{:.1} aliasing", *n as f64 / frames),
                    _ => format!("{:.1} uav", *n as f64 / frames),
                })
                .collect();
            let file = f.rsplit(['\\', '/']).next().unwrap_or(f);
            format!("{:.1} at {file}:{l} in {:.1} calls [{}]", *n as f64 / frames, *calls.get(&(*f, *l)).unwrap_or(&0) as f64 / frames, what.join(", "))
        })
        .collect();
    tracing::info!(
        "barriers per frame (VICTORY_BARRIER_CENSUS): {:.0} in {:.0} calls; by line: {}",
        total as f64 / frames,
        ncalls as f64 / frames,
        text.join("; ")
    );
    SAYING.store(false, Ordering::Relaxed);
}

/// `device.CreateComputePipelineState(desc)`, the pipeline named after the line that made it
/// (`victory <file>:<line>`), so that a GPU trace tells the layer's own passes apart.
///
/// # Safety
/// As `ID3D12Device::CreateComputePipelineState`.
#[track_caller]
pub(crate) unsafe fn ccps<T: windows::core::Interface>(
    device: &ID3D12Device,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
) -> windows::core::Result<T> {
    let at = std::panic::Location::caller();
    // SAFETY: the caller's.
    let made: windows::core::Result<T> = unsafe { device.CreateComputePipelineState(desc) };
    if let Ok(p) = &made
        && let Ok(object) = p.cast::<ID3D12Object>()
    {
        let file = at.file().rsplit(['\\', '/']).next().unwrap_or(at.file());
        // SAFETY: a plain call on a live object.
        let _ = unsafe { object.SetName(&windows::core::HSTRING::from(format!("victory {file}:{}", at.line()))) };
    }
    made
}

static COPIES: Mutex<Option<HashMap<(&'static str, u32, u8), (u64, u64)>>> = Mutex::new(None);
static COPY_SINCE: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);

fn texels(location: &D3D12_TEXTURE_COPY_LOCATION, b: Option<&D3D12_BOX>) -> u64 {
    if let Some(b) = b {
        return u64::from(b.right - b.left) * u64::from(b.bottom - b.top) * u64::from(b.back - b.front);
    }
    if location.Type == D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT {
        // SAFETY: the footprint member of a placed-footprint location.
        let f = unsafe { &location.Anonymous.PlacedFootprint.Footprint };
        return u64::from(f.Width) * u64::from(f.Height) * u64::from(f.Depth);
    }
    // A live resource of the caller's location.
    let Some(r) = location.pResource.as_ref() else { return 0 };
    // SAFETY: a plain call.
    let d = unsafe { r.GetDesc() };
    // The subresource's size is not looked up: the whole top level.
    d.Width * u64::from(d.Height)
}

fn copy_record(at: &'static std::panic::Location<'static>, kind: u8, amount: u64) {
    {
        let mut c = COPIES.lock().unwrap_or_else(|e| e.into_inner());
        let e = c.get_or_insert_default().entry((at.file(), at.line(), kind)).or_insert((0, 0));
        e.0 += 1;
        e.1 += amount;
    }
    let mut since = COPY_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let (began, frame0) = *since.get_or_insert((std::time::Instant::now(), crate::frame::current()));
    if began.elapsed() < std::time::Duration::from_secs(10) {
        return;
    }
    let frames = (crate::frame::current().saturating_sub(frame0)).max(1) as f64;
    *since = Some((std::time::Instant::now(), crate::frame::current()));
    drop(since);
    let c = COPIES.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut rows: Vec<_> = c.into_iter().collect();
    rows.sort_by_key(|(_, (_, a))| std::cmp::Reverse(*a));
    let text: Vec<String> = rows
        .iter()
        .take(16)
        .map(|((f, l, k), (n, a))| {
            let file = f.rsplit(['\\', '/']).next().unwrap_or(f);
            let what = ["texture texels", "buffer bytes", "resource bytes"][*k as usize];
            format!("{file}:{l} {:.1} calls {:.2} M {what}", *n as f64 / frames, *a as f64 / frames / 1e6)
        })
        .collect();
    tracing::info!("copies per frame (VICTORY_BARRIER_CENSUS): {}", text.join("; "));
}

/// `list.CopyTextureRegion(..)`, counted.
///
/// # Safety
/// As `ID3D12GraphicsCommandList::CopyTextureRegion`.
#[track_caller]
pub(crate) unsafe fn ctr(
    list: &ID3D12GraphicsCommandList,
    dst: *const D3D12_TEXTURE_COPY_LOCATION,
    x: u32,
    y: u32,
    z: u32,
    src: *const D3D12_TEXTURE_COPY_LOCATION,
    b: Option<*const D3D12_BOX>,
) {
    if on() {
        // SAFETY: the caller's pointers are live for the call.
        let n = unsafe { texels(&*src, b.and_then(|b| b.as_ref())) };
        let _ = dst;
        copy_record(std::panic::Location::caller(), 0, n);
    }
    // SAFETY: the caller's.
    unsafe { list.CopyTextureRegion(dst, x, y, z, src, b) }
}

/// `list.CopyBufferRegion(..)`, counted.
///
/// # Safety
/// As `ID3D12GraphicsCommandList::CopyBufferRegion`.
#[track_caller]
pub(crate) unsafe fn cbr(list: &ID3D12GraphicsCommandList, dst: &ID3D12Resource, dst_at: u64, src: &ID3D12Resource, src_at: u64, n: u64) {
    if on() {
        copy_record(std::panic::Location::caller(), 1, n);
    }
    // SAFETY: the caller's.
    unsafe { list.CopyBufferRegion(dst, dst_at, src, src_at, n) }
}

/// `VICTORY_AB_LINES=<n>` (measuring): an experiment switch that flips every `n` frame-rate
/// lines inside one run ([`ab_b`]), each line tagged with the phase it measured (`ab=A`,
/// `ab=B`; `*` on the first line after a flip), so that both sides see the same scene,
/// card temperature and run.
static AB_B: AtomicBool = AtomicBool::new(false);
static AB_LINES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn ab_every() -> u64 {
    static N: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_AB_LINES").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Whether the B side of the experiment runs now (always false without `VICTORY_AB_LINES`).
pub(crate) fn ab_b() -> bool {
    AB_B.load(Ordering::Relaxed)
}

/// At a frame-rate line: the tag of the phase it measured, then the flip if due.
pub(crate) fn ab_line() -> String {
    let every = ab_every();
    if every == 0 {
        return String::new();
    }
    let n = AB_LINES.fetch_add(1, Ordering::Relaxed);
    let b = AB_B.load(Ordering::Relaxed);
    let tag = format!(" ab={}{}", if b { "B" } else { "A" }, if n.is_multiple_of(every) { "*" } else { "" });
    if (n + 1).is_multiple_of(every) {
        AB_B.store(!b, Ordering::Relaxed);
    }
    tag
}

/// (type, sync before, sync after, access before, access after) -> barriers, of the
/// title's barrier groups (`VICTORY_BARRIER_CENSUS=1`).
static GROUPS: Mutex<Option<HashMap<(u32, u32, u32, u32, u32), u64>>> = Mutex::new(None);
static GROUP_SINCE: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);

/// The barriers of the title's `count` barrier groups at `groups` (D3D12_BARRIER_GROUP:
/// type, count, pointer; global barriers 16 bytes, texture 64, buffer 40, each starting
/// with sync before, sync after, access before, access after), as those four words with
/// the type; `None` if the groups do not look like that.
///
/// # Safety
/// `groups` is null or the title's array of `count` groups, live for the call.
pub(crate) unsafe fn group_barriers(count: u32, groups: *const u8) -> Option<Vec<(u32, [u32; 4])>> {
    if groups.is_null() || count > 256 {
        return None;
    }
    let mut out = Vec::new();
    // Groups with no barriers, noted as kind 999.
    let mut empty = 0u32;
    for g in 0..count as usize {
        // SAFETY: the caller's array.
        let (kind, n, at) = unsafe {
            let p = groups.add(g * 16);
            (p.cast::<u32>().read_unaligned(), p.add(4).cast::<u32>().read_unaligned(), p.add(8).cast::<*const u8>().read_unaligned())
        };
        let stride = match kind {
            0 => 16,
            1 => 64,
            2 => 40,
            _ => {
                // An unknown kind: noted with its count and first words.
                // SAFETY: the caller's array (the group's 16 bytes).
                let w = unsafe { groups.add(g * 16).cast::<[u32; 4]>().read_unaligned() };
                out.push((1000 + kind.min(999), w));
                continue;
            }
        };
        if n > 4096 || (n > 0 && at.is_null()) {
            return None;
        }
        if n == 0 {
            empty += 1;
        }
        for b in 0..n as usize {
            // SAFETY: the group's array of `n` barriers.
            let w = unsafe { at.add(b * stride).cast::<[u32; 4]>().read_unaligned() };
            out.push((kind, w));
        }
    }
    if empty > 0 {
        out.push((999, [empty, count, 0, 0]));
    }
    Some(out)
}

/// Counts the title's barrier groups' barriers by kind (`VICTORY_BARRIER_CENSUS=1`).
pub(crate) fn groups_seen(barriers: &[(u32, [u32; 4])]) {
    if !on() {
        return;
    }
    {
        let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        let g = g.get_or_insert_default();
        for (k, w) in barriers {
            *g.entry((*k, w[0], w[1], w[2], w[3])).or_insert(0) += 1;
        }
    }
    let mut since = GROUP_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let (began, frame0) = *since.get_or_insert((std::time::Instant::now(), crate::frame::current()));
    if began.elapsed() < std::time::Duration::from_secs(10) {
        return;
    }
    let frames = (crate::frame::current().saturating_sub(frame0)).max(1) as f64;
    *since = Some((std::time::Instant::now(), crate::frame::current()));
    drop(since);
    let g = GROUPS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut rows: Vec<_> = g.into_iter().collect();
    rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let text: Vec<String> = rows
        .iter()
        .take(24)
        .map(|((k, sb, sa, ab, aa), n)| format!("{:.1} t{k} sync {sb:#x}->{sa:#x} access {ab:#x}->{aa:#x}", *n as f64 / frames))
        .collect();
    tracing::info!("title barrier groups per frame (VICTORY_BARRIER_CENSUS): {}", text.join("; "));
}

/// `VICTORY_GROUP_SCOPE` (experiment; `1`, or `ab` with [`ab_b`]): a title barrier group
/// records the wait for earlier shader writes only if one of its barriers waits for
/// something (sync before and after not NONE) that wrote through unordered access, a copy,
/// or any access (COMMON). Render target and depth writes are ordered by the state
/// changes the layer records at each use; discards (sync after NONE) and first uses (sync
/// before NONE) wait for nothing.
pub(crate) fn group_scope() -> bool {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    match *MODE.get_or_init(|| match std::env::var("VICTORY_GROUP_SCOPE").as_deref() {
        Ok("1") => 1,
        Ok("ab") => 2,
        _ => 0,
    }) {
        1 => true,
        2 => ab_b(),
        _ => false,
    }
}

/// Whether the barriers of a title group wait for earlier writes [`group_scope`] keeps.
pub(crate) fn group_waits(barriers: &[(u32, [u32; 4])]) -> bool {
    const UNORDERED: u32 = 0x10;
    const COPY_DEST: u32 = 0x400;
    const AS_WRITE: u32 = 0x8000;
    const NO_ACCESS: u32 = 0x8000_0000;
    barriers.iter().any(|(kind, [sync_before, sync_after, before, _])| {
        *kind >= 3
            || (*sync_before != 0
                && *sync_after != 0
                && *before != NO_ACCESS
                && (*before == 0 || before & (UNORDERED | COPY_DEST | AS_WRITE) != 0))
    })
}

/// Title groups that recorded no wait by [`group_waits`], and all decided.
pub(crate) static SCOPED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
