//! Registry snapshot persistence — ADR 0002.
//!
//! A snapshot image is a versioned, fixed-layout binary encoding of the
//! registry: 32-byte header + resource records + grant records, each
//! section CRC32-protected. Images live in a 4-slot circular ring on a
//! [`BlockDevice`]; each save bumps a generation counter, and restore
//! picks the newest image whose CRCs all validate — torn writes lose the
//! newest save, never corrupt state.
//!
//! All-or-nothing: a section failing CRC invalidates the whole image.
//! No serde, no alloc — hand-rolled codec, host-testable.

use crate::registry::{Registry, RestoreOutcome, MAX_GRANTS, MAX_RESOURCES, NAME_LEN};
use crate::{
    CapabilitySet, KernelError, PresenceState, Resource, ResourceId, ResourceType, ShareGrant,
    TrustLevel,
};

/// Block size the codec assumes — 512 B, the virtio/QSPI-NOR standard.
pub const BLOCK_SIZE: usize = 512;
/// Slots in the circular ring — wear-leveling + torn-write recovery.
pub const SLOT_COUNT: usize = 4;
/// Blocks per slot — must fit the largest possible image (v4 resource
/// records carry a 16-byte name; worst case needs 9 blocks).
pub const SLOT_STRIDE_BLOCKS: usize = 9;
/// Bytes per slot on the device.
pub const SLOT_SIZE: usize = SLOT_STRIDE_BLOCKS * BLOCK_SIZE;
/// Largest possible image (all slots full).
pub const MAX_IMAGE_SIZE: usize = 32 + MAX_RESOURCES * REC_SIZE + 4 + MAX_GRANTS * GRC_SIZE + 4;

const MAGIC: u32 = u32::from_le_bytes(*b"TROS");
// v2: grant records gained issued_at (u64); v3: resource records gained
// hw_id (u64); v4: resource records gained name[16] — older images are
// rejected as UnsupportedVersion and the ring falls back to a fresh boot.
const VERSION: u16 = 4;
const HEADER_SIZE: usize = 32;
const REC_SIZE: usize = 36;
const GRC_SIZE: usize = 28;

/// Errors specific to snapshot encode/decode/device IO.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SnapshotError {
    /// Buffer too small for the image being encoded.
    BufferTooSmall,
    /// Image magic/version/header CRC wrong — not one of ours.
    BadHeader,
    /// Format version newer than this build understands.
    UnsupportedVersion,
    /// Resource or grant section CRC mismatch — torn/corrupt image.
    SectionCrc,
    /// Section lengths inconsistent with counts/payload length.
    Malformed,
    /// No valid image found in any ring slot.
    NoValidImage,
    /// Underlying block device failed.
    Device,
}

impl From<KernelError> for SnapshotError {
    fn from(_: KernelError) -> Self {
        SnapshotError::Device
    }
}

/// Minimal block-device boundary — the codec's only view of storage.
/// Implemented by virtio-blk (QEMU), QSPI flash (RP2040), RAM (tests).
pub trait BlockDevice {
    /// Total blocks of `BLOCK_SIZE` bytes.
    fn block_count(&self) -> u32;
    /// Read `buf.len()/BLOCK_SIZE` consecutive blocks starting at `lba`.
    fn read_blocks(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError>;
    /// Write `buf` as consecutive blocks starting at `lba`.
    fn write_blocks(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError>;
}

/// Decoded snapshot contents — fixed arrays, no alloc.
pub struct SnapshotData {
    /// Generation this image was written with.
    pub gen: u32,
    /// Resource records (first `resource_count` valid).
    pub resources: [Resource; MAX_RESOURCES],
    /// Number of valid entries in `resources`.
    pub resource_count: usize,
    /// Grant records (first `grant_count` valid).
    pub grants: [ShareGrant; MAX_GRANTS],
    /// Number of valid entries in `grants`.
    pub grant_count: usize,
}

/// What restore applied — mirrors `Registry::restore_records`.
pub type RestoreInfo = RestoreOutcome;

// ---------------------------------------------------------------------------
// CRC32 (IEEE 802.3, reflected) — table generated at compile time.
// ---------------------------------------------------------------------------

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

/// CRC32 over `data` (IEEE polynomial, init/xorout 0xFFFFFFFF).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc = CRC_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// ---------------------------------------------------------------------------
// Encode / decode
// ---------------------------------------------------------------------------

fn put_u16(out: &mut [u8], off: usize, v: u16) {
    out[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(out: &mut [u8], off: usize, v: u32) {
    out[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn get_u16(img: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([img[off], img[off + 1]])
}
fn get_u32(img: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([img[off], img[off + 1], img[off + 2], img[off + 3]])
}
fn put_u64(out: &mut [u8], off: usize, v: u64) {
    out[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
fn get_u64(img: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        img[off],
        img[off + 1],
        img[off + 2],
        img[off + 3],
        img[off + 4],
        img[off + 5],
        img[off + 6],
        img[off + 7],
    ])
}

fn rtype_to_u8(t: ResourceType) -> u8 {
    match t {
        ResourceType::Compute => 0,
        ResourceType::Memory => 1,
        ResourceType::Storage => 2,
        ResourceType::Network => 3,
        ResourceType::Sensor => 4,
        ResourceType::Device => 5,
        ResourceType::Application => 6,
        ResourceType::User => 7,
        ResourceType::Driver => 8,
        ResourceType::Clock => 10,
        ResourceType::Other => 9,
    }
}

fn rtype_from_u8(v: u8) -> Option<ResourceType> {
    Some(match v {
        0 => ResourceType::Compute,
        1 => ResourceType::Memory,
        2 => ResourceType::Storage,
        3 => ResourceType::Network,
        4 => ResourceType::Sensor,
        5 => ResourceType::Device,
        6 => ResourceType::Application,
        7 => ResourceType::User,
        8 => ResourceType::Driver,
        9 => ResourceType::Other,
        10 => ResourceType::Clock,
        _ => return None,
    })
}

fn trust_to_u8(t: TrustLevel) -> u8 {
    match t {
        TrustLevel::Untrusted => 0,
        TrustLevel::Degraded => 1,
        TrustLevel::Nominal => 2,
        TrustLevel::Trusted => 3,
    }
}

fn trust_from_u8(v: u8) -> Option<TrustLevel> {
    Some(match v {
        0 => TrustLevel::Untrusted,
        1 => TrustLevel::Degraded,
        2 => TrustLevel::Nominal,
        3 => TrustLevel::Trusted,
        _ => return None,
    })
}

fn presence_to_u8(p: PresenceState) -> u8 {
    match p {
        PresenceState::Present => 0,
        PresenceState::Absent => 1,
        PresenceState::Stale => 2,
        PresenceState::Unreachable => 3,
    }
}

fn presence_from_u8(v: u8) -> Option<PresenceState> {
    Some(match v {
        0 => PresenceState::Present,
        1 => PresenceState::Absent,
        2 => PresenceState::Stale,
        3 => PresenceState::Unreachable,
        _ => return None,
    })
}

fn encode_resource(rec: &mut [u8], r: &Resource) {
    put_u32(rec, 0, r.id.0);
    put_u32(rec, 4, r.owner.0);
    rec[8] = rtype_to_u8(r.rtype);
    rec[9] = r.capabilities.0;
    rec[10] = trust_to_u8(r.trust);
    rec[11] = presence_to_u8(r.presence);
    put_u64(rec, 12, r.hw_id);
    rec[20..20 + NAME_LEN].copy_from_slice(&r.name);
}

fn decode_resource(rec: &[u8]) -> Option<Resource> {
    let mut name = [0u8; NAME_LEN];
    name.copy_from_slice(&rec[20..20 + NAME_LEN]);
    Some(Resource {
        id: ResourceId(get_u32(rec, 0)),
        owner: ResourceId(get_u32(rec, 4)),
        name,
        rtype: rtype_from_u8(rec[8])?,
        capabilities: CapabilitySet(rec[9]),
        trust: trust_from_u8(rec[10])?,
        presence: presence_from_u8(rec[11])?,
        hw_id: get_u64(rec, 12),
    })
}

fn encode_grant(rec: &mut [u8], g: &ShareGrant) {
    put_u32(rec, 0, g.id);
    put_u32(rec, 4, g.granter.0);
    put_u32(rec, 8, g.grantee.0);
    put_u32(rec, 12, g.resource.0);
    rec[16] = g.capabilities.0;
    put_u64(rec, 20, g.issued_at);
}

fn decode_grant(rec: &[u8]) -> Option<ShareGrant> {
    Some(ShareGrant {
        id: get_u32(rec, 0),
        issued_at: get_u64(rec, 20),
        granter: ResourceId(get_u32(rec, 4)),
        grantee: ResourceId(get_u32(rec, 8)),
        resource: ResourceId(get_u32(rec, 12)),
        capabilities: CapabilitySet(rec[16]),
    })
}

/// Encode the registry into `out` as a snapshot image.
///
/// `out` must be at least [`MAX_IMAGE_SIZE`] bytes; returns the actual
/// image length (header + payload). The remainder of the slot is left
/// untouched — callers zero-pad to the slot stride.
pub fn encode_image(reg: &Registry, gen: u32, out: &mut [u8]) -> Result<usize, SnapshotError> {
    if out.len() < MAX_IMAGE_SIZE {
        return Err(SnapshotError::BufferTooSmall);
    }
    let res_count = reg.iter().count();
    let grant_count = reg.grants().count();
    let res_len = res_count * REC_SIZE + 4;
    let grant_len = grant_count * GRC_SIZE + 4;
    let payload_len = res_len + grant_len;
    let image_len = HEADER_SIZE + payload_len;

    // Header (32 B). CRC covers bytes [0..20) — everything before the
    // crc field at offset 20.
    out[..HEADER_SIZE].fill(0);
    put_u32(out, 0, MAGIC);
    put_u16(out, 4, VERSION);
    put_u16(out, 6, 0);
    put_u32(out, 8, gen);
    put_u16(out, 12, res_count as u16);
    put_u16(out, 14, grant_count as u16);
    put_u32(out, 16, payload_len as u32);
    let hcrc = crc32(&out[..20]);
    put_u32(out, 20, hcrc);

    // Resource section: records then CRC32.
    let mut off = HEADER_SIZE;
    for r in reg.iter() {
        encode_resource(&mut out[off..off + REC_SIZE], r);
        off += REC_SIZE;
    }
    let rcrc = crc32(&out[HEADER_SIZE..off]);
    put_u32(out, off, rcrc);
    off += 4;

    // Grant section.
    let gstart = off;
    for g in reg.grants() {
        encode_grant(&mut out[off..off + GRC_SIZE], g);
        off += GRC_SIZE;
    }
    let gcrc = crc32(&out[gstart..off]);
    put_u32(out, off, gcrc);
    off += 4;

    debug_assert_eq!(off, image_len);
    Ok(image_len)
}

/// Decode and validate a snapshot image. `img` may be a full slot
/// (SLOT_SIZE); only `32 + payload_len` bytes are examined.
pub fn decode_image(img: &[u8]) -> Result<SnapshotData, SnapshotError> {
    if img.len() < HEADER_SIZE {
        return Err(SnapshotError::Malformed);
    }
    if get_u32(img, 0) != MAGIC {
        return Err(SnapshotError::BadHeader);
    }
    let version = get_u16(img, 4);
    if version != VERSION {
        return Err(SnapshotError::UnsupportedVersion);
    }
    if crc32(&img[..20]) != get_u32(img, 20) {
        return Err(SnapshotError::BadHeader);
    }

    let gen = get_u32(img, 8);
    let res_count = get_u16(img, 12) as usize;
    let grant_count = get_u16(img, 14) as usize;
    let payload_len = get_u32(img, 16) as usize;

    if res_count > MAX_RESOURCES || grant_count > MAX_GRANTS {
        return Err(SnapshotError::Malformed);
    }
    let expected_payload = res_count * REC_SIZE + 4 + grant_count * GRC_SIZE + 4;
    if payload_len != expected_payload || img.len() < HEADER_SIZE + payload_len {
        return Err(SnapshotError::Malformed);
    }

    let mut data = SnapshotData {
        gen,
        resources: [Resource {
            id: ResourceId::INVALID,
            name: [0; NAME_LEN],
            rtype: ResourceType::Other,
            capabilities: CapabilitySet::EMPTY,
            trust: TrustLevel::Untrusted,
            presence: PresenceState::Absent,
            owner: ResourceId::INVALID,
            hw_id: 0,
        }; MAX_RESOURCES],
        resource_count: res_count,
        grants: [ShareGrant {
            id: 0,
            issued_at: 0,
            granter: ResourceId::INVALID,
            grantee: ResourceId::INVALID,
            resource: ResourceId::INVALID,
            capabilities: CapabilitySet::EMPTY,
        }; MAX_GRANTS],
        grant_count,
    };

    // Resource section.
    let mut off = HEADER_SIZE;
    for slot in data.resources.iter_mut().take(res_count) {
        *slot = decode_resource(&img[off..off + REC_SIZE]).ok_or(SnapshotError::Malformed)?;
        off += REC_SIZE;
    }
    if crc32(&img[HEADER_SIZE..off]) != get_u32(img, off) {
        return Err(SnapshotError::SectionCrc);
    }
    off += 4;

    // Grant section.
    let gstart = off;
    for slot in data.grants.iter_mut().take(grant_count) {
        *slot = decode_grant(&img[off..off + GRC_SIZE]).ok_or(SnapshotError::Malformed)?;
        off += GRC_SIZE;
    }
    if crc32(&img[gstart..off]) != get_u32(img, off) {
        return Err(SnapshotError::SectionCrc);
    }

    Ok(data)
}

// ---------------------------------------------------------------------------
// Slot ring on a BlockDevice
// ---------------------------------------------------------------------------

/// Read just the header of slot `slot`; returns its generation if the
/// header itself validates (payload CRCs are checked later, at restore).
fn slot_gen(dev: &mut dyn BlockDevice, slot: usize) -> Result<Option<u32>, SnapshotError> {
    let mut buf = [0u8; BLOCK_SIZE];
    dev.read_blocks((slot * SLOT_STRIDE_BLOCKS) as u32, &mut buf)?;
    if buf.len() < HEADER_SIZE || get_u32(&buf, 0) != MAGIC {
        return Ok(None);
    }
    if get_u16(&buf, 4) != VERSION {
        return Ok(None);
    }
    if crc32(&buf[..20]) != get_u32(&buf, 20) {
        return Ok(None);
    }
    Ok(Some(get_u32(&buf, 8)))
}

/// Newest generation present in the ring (0 = empty/never written).
pub fn latest_gen(dev: &mut dyn BlockDevice) -> Result<u32, SnapshotError> {
    let mut best = 0u32;
    for slot in 0..SLOT_COUNT {
        if let Some(gen) = slot_gen(dev, slot)? {
            best = best.max(gen);
        }
    }
    Ok(best)
}

/// Save the registry as a new snapshot image in the ring.
/// Returns the generation written.
pub fn save_to_device(dev: &mut dyn BlockDevice, reg: &Registry) -> Result<u32, SnapshotError> {
    if dev.block_count() < (SLOT_COUNT * SLOT_STRIDE_BLOCKS) as u32 {
        return Err(SnapshotError::Malformed);
    }
    let gen = latest_gen(dev)?.wrapping_add(1).max(1);
    let slot = ((gen as usize) - 1) % SLOT_COUNT;

    let mut image = [0u8; SLOT_SIZE];
    let len = encode_image(reg, gen, &mut image)?;
    // Zero-pad to slot stride so stale bytes never leak into the image.
    image[len..].fill(0);

    let lba = (slot * SLOT_STRIDE_BLOCKS) as u32;
    dev.write_blocks(lba, &image[..SLOT_SIZE])?;
    Ok(gen)
}

/// Restore the newest *fully valid* image into `reg`.
///
/// Scans slot headers newest-first, then validates each candidate's
/// section CRCs — a torn newest image falls back to the previous good
/// one. Returns `NoValidImage` if the ring is empty or all corrupt.
pub fn restore_from_device(
    dev: &mut dyn BlockDevice,
    reg: &mut Registry,
) -> Result<RestoreInfo, SnapshotError> {
    // Collect header-valid candidates, newest generation first.
    let mut candidates = [(0usize, 0u32); SLOT_COUNT];
    let mut n = 0usize;
    for slot in 0..SLOT_COUNT {
        if let Some(gen) = slot_gen(dev, slot)? {
            candidates[n] = (slot, gen);
            n += 1;
        }
    }
    candidates[..n].sort_unstable_by_key(|&(_, gen)| core::cmp::Reverse(gen));

    let mut image = [0u8; SLOT_SIZE];
    for &(slot, _) in candidates[..n].iter() {
        let lba = (slot * SLOT_STRIDE_BLOCKS) as u32;
        dev.read_blocks(lba, &mut image)?;
        let data = match decode_image(&image) {
            Ok(d) => d,
            Err(_) => continue, // torn/corrupt — try older generation
        };
        return Ok(reg.restore_records(
            &data.resources[..data.resource_count],
            &data.grants[..data.grant_count],
        ));
    }
    Err(SnapshotError::NoValidImage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vector() {
        // CRC32("123456789") = 0xCBF43926
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
