//! Snapshot codec + slot-ring tests — ADR 0002 semantics.

use resource_core::snapshot::{
    self, BlockDevice, SnapshotError, BLOCK_SIZE, SLOT_COUNT, SLOT_STRIDE_BLOCKS,
};
use resource_core::{
    Capability, CapabilitySet, KernelError, PresenceState, Registry, ResourceId, ResourceType,
    TrustLevel,
};

/// RAM-backed block device — stands in for virtio-blk/QSPI flash.
struct RamDev {
    blocks: Vec<u8>,
}

impl RamDev {
    fn new(nblocks: usize) -> Self {
        Self {
            blocks: vec![0u8; nblocks * BLOCK_SIZE],
        }
    }
}

impl BlockDevice for RamDev {
    fn block_count(&self) -> u32 {
        (self.blocks.len() / BLOCK_SIZE) as u32
    }

    fn read_blocks(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), KernelError> {
        let start = lba as usize * BLOCK_SIZE;
        let end = start + buf.len();
        if end > self.blocks.len() || !buf.len().is_multiple_of(BLOCK_SIZE) {
            return Err(KernelError::BadPresence);
        }
        buf.copy_from_slice(&self.blocks[start..end]);
        Ok(())
    }

    fn write_blocks(&mut self, lba: u32, buf: &[u8]) -> Result<(), KernelError> {
        let start = lba as usize * BLOCK_SIZE;
        let end = start + buf.len();
        if end > self.blocks.len() || !buf.len().is_multiple_of(BLOCK_SIZE) {
            return Err(KernelError::BadPresence);
        }
        self.blocks[start..end].copy_from_slice(buf);
        Ok(())
    }
}

fn dev() -> RamDev {
    RamDev::new(SLOT_COUNT * SLOT_STRIDE_BLOCKS)
}

fn populated_registry() -> Registry {
    let mut reg = Registry::new();
    let rw = CapabilitySet::EMPTY
        .with(Capability::Read)
        .with(Capability::Write);
    let uart = reg
        .register(
            ResourceType::Device,
            rw,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        )
        .unwrap();
    let client = reg
        .register(
            ResourceType::Application,
            CapabilitySet::EMPTY,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        )
        .unwrap();
    // Non-zero issued_at proves the codec carries the timestamp field.
    reg.grant(ResourceId::INVALID, client, uart, rw, 1_700_000_000)
        .unwrap();
    reg
}

#[test]
fn encode_decode_roundtrip() {
    let reg = populated_registry();
    let mut img = [0u8; snapshot::MAX_IMAGE_SIZE];
    let len = snapshot::encode_image(&reg, 7, &mut img).unwrap();
    let data = snapshot::decode_image(&img[..len]).unwrap();

    assert_eq!(data.gen, 7);
    assert_eq!(data.resource_count, 2);
    assert_eq!(data.grant_count, 1);
    assert!(data.resources[..2]
        .iter()
        .any(|r| r.rtype == ResourceType::Device));
    assert!(data.resources[..2]
        .iter()
        .any(|r| r.rtype == ResourceType::Application));
    assert_eq!(
        data.grants[0].capabilities,
        CapabilitySet::EMPTY
            .with(Capability::Read)
            .with(Capability::Write)
    );
    assert_eq!(data.grants[0].issued_at, 1_700_000_000);
}

#[test]
fn save_restore_roundtrip_via_device() {
    let reg = populated_registry();
    let mut d = dev();
    let gen = snapshot::save_to_device(&mut d, &reg).unwrap();
    assert_eq!(gen, 1);

    let mut restored = Registry::new();
    let info = snapshot::restore_from_device(&mut d, &mut restored).unwrap();
    assert_eq!(info.resources, 2);
    assert_eq!(info.grants, 1);
    assert_eq!(restored.iter().count(), 2);
    assert_eq!(restored.grants().count(), 1);

    // Restored registry is fully functional: authorize still works.
    let uart = restored
        .iter()
        .find(|r| r.rtype == ResourceType::Device)
        .unwrap();
    let client = restored
        .iter()
        .find(|r| r.rtype == ResourceType::Application)
        .unwrap();
    assert!(restored
        .authorize(client.id, uart.id, Capability::Write)
        .is_ok());
}

#[test]
fn empty_ring_restore_is_no_valid_image() {
    let mut d = dev();
    let mut reg = Registry::new();
    assert_eq!(
        snapshot::restore_from_device(&mut d, &mut reg),
        Err(SnapshotError::NoValidImage)
    );
}

#[test]
fn generations_increment_and_ring_wraps() {
    let reg = populated_registry();
    let mut d = dev();
    for expected in 1..=6u32 {
        let gen = snapshot::save_to_device(&mut d, &reg).unwrap();
        assert_eq!(gen, expected);
    }
    assert_eq!(snapshot::latest_gen(&mut d).unwrap(), 6);
}

#[test]
fn newest_valid_wins_torn_write_falls_back() {
    let reg = populated_registry();
    let mut d = dev();
    snapshot::save_to_device(&mut d, &reg).unwrap(); // gen 1, slot 0

    // Corrupt the newest image's grant-section CRC (torn write).
    // gen-1 image is tiny (~84 B): grant CRC sits at offset 80.
    d.blocks[80] ^= 0xFF;

    // Restore must fall back — but gen 1 is the ONLY image, so this
    // should now fail (proves CRC actually guards).
    let mut fresh = Registry::new();
    assert_eq!(
        snapshot::restore_from_device(&mut d, &mut fresh),
        Err(SnapshotError::NoValidImage)
    );
}

#[test]
fn torn_newest_falls_back_to_older_good() {
    let mut reg = populated_registry();
    let mut d = dev();
    snapshot::save_to_device(&mut d, &reg).unwrap(); // gen 1 slot 0

    // Mutate registry, save gen 2 (slot 1).
    let extra = reg
        .register(
            ResourceType::Sensor,
            CapabilitySet::EMPTY.with(Capability::Read),
            TrustLevel::Trusted,
            PresenceState::Present,
            ResourceId::INVALID,
        )
        .unwrap();
    snapshot::save_to_device(&mut d, &reg).unwrap(); // gen 2 slot 1

    // Torn-write gen 2: flip a byte in its resource section.
    let slot1_start = SLOT_STRIDE_BLOCKS * BLOCK_SIZE;
    d.blocks[slot1_start + header_offset()] ^= 0xFF;

    let mut restored = Registry::new();
    snapshot::restore_from_device(&mut d, &mut restored).unwrap();
    // Falls back to gen 1: 2 resources, no sensor.
    assert_eq!(restored.iter().count(), 2);
    assert!(restored.iter().all(|r| r.id != extra));
}

fn header_offset() -> usize {
    40 // inside header+first record area of the image
}

#[test]
fn bad_magic_rejected() {
    let mut img = [0u8; snapshot::MAX_IMAGE_SIZE];
    let reg = populated_registry();
    snapshot::encode_image(&reg, 1, &mut img).unwrap();
    img[0] = 0;
    assert!(matches!(
        snapshot::decode_image(&img),
        Err(SnapshotError::BadHeader)
    ));
}

#[test]
fn device_too_small_rejected() {
    let reg = populated_registry();
    let mut tiny = RamDev::new(2);
    assert_eq!(
        snapshot::save_to_device(&mut tiny, &reg),
        Err(SnapshotError::Malformed)
    );
}

#[test]
fn grant_with_unknown_party_dropped_on_restore() {
    // Build an image whose grant references a nonexistent grantee by
    // hand-encoding: easier path — restore_records semantic check.
    let mut reg = Registry::new();
    let a = reg
        .register(
            ResourceType::Device,
            CapabilitySet::EMPTY,
            TrustLevel::Nominal,
            PresenceState::Present,
            ResourceId::INVALID,
        )
        .unwrap();
    let bogus = resource_core::ShareGrant {
        id: 99,
        issued_at: 0,
        granter: ResourceId::INVALID,
        grantee: ResourceId::new(50, 1), // never registered
        resource: a,
        capabilities: CapabilitySet::EMPTY.with(Capability::Read),
    };
    let outcome = reg.restore_records(&[], &[bogus]);
    assert_eq!(outcome.grants, 0);
    assert_eq!(outcome.dropped_grants, 1);
}
