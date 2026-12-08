//! Host-only Intel HD Audio protocol helpers. No MMIO, DMA ownership, or playback.
//! Wire fields follow Intel HDA 1.0a, sections 3.3, 3.6, 4.5 and 7.3.
use crate::dma::{self, Owner, Pool};
use alloc::vec::Vec;

// Command bits 26:20 hold the NID; bit 27 is reserved.
const MAX_NODE_ID: u8 = 0x7f;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Full,
    Timeout,
    NoRoute,
    Allocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControllerCaps {
    pub dma64: bool,
    pub output_streams: u8,
    pub input_streams: u8,
    pub bidirectional_streams: u8,
    /// None for the reserved NSDO encoding 3.
    pub serial_outputs: Option<u8>,
    pub major: u8,
    pub minor: u8,
    /// STATESTS is a state-change mask, not a persistent codec presence register.
    pub codec_changes: u16,
}

impl ControllerCaps {
    pub fn decode(gcap: u16, vmin: u8, vmaj: u8, statests: u16) -> Self {
        Self {
            dma64: gcap & 1 != 0,
            output_streams: (gcap >> 12) as u8,
            input_streams: ((gcap >> 8) & 15) as u8,
            bidirectional_streams: ((gcap >> 3) & 31) as u8,
            serial_outputs: match (gcap >> 1) & 3 {
                0 => Some(1),
                1 => Some(2),
                2 => Some(4),
                _ => None,
            },
            major: vmaj,
            minor: vmin,
            codec_changes: statests & 0x7fff,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingSize {
    Two,
    Sixteen,
    TwoFiftySix,
}

impl RingSize {
    pub fn entries(self) -> u16 {
        match self {
            Self::Two => 2,
            Self::Sixteen => 16,
            Self::TwoFiftySix => 256,
        }
    }

    pub fn select_bits(self) -> u8 {
        match self {
            Self::Two => 0,
            Self::Sixteen => 1,
            Self::TwoFiftySix => 2,
        }
    }

    /// Select the largest size advertised by CORBSIZE or RIRBSIZE bits 6:4.
    pub fn supported(register: u8) -> Result<Self, Error> {
        if register & 0x40 != 0 {
            Ok(Self::TwoFiftySix)
        } else if register & 0x20 != 0 {
            Ok(Self::Sixteen)
        } else if register & 0x10 != 0 {
            Ok(Self::Two)
        } else {
            Err(Error::Invalid)
        }
    }

    pub fn next(self, pointer: u16) -> Result<u16, Error> {
        if pointer >= self.entries() {
            return Err(Error::Invalid);
        }
        Ok((pointer + 1) % self.entries())
    }
}

/// Software ring model: both pointers start at zero, first transfer uses slot 1.
/// Reserves one slot to distinguish full/empty. For RIRB this is a conservative
/// service bound, not hardware backpressure: real DMA can overwrite unread data.
pub struct Ring<T: Copy> {
    size: RingSize,
    slots: [Option<T>; 256],
    read: u16,
    write: u16,
}

pub type Corb = Ring<u32>;
pub type Rirb = Ring<Response>;

impl<T: Copy> Ring<T> {
    pub fn new(size: RingSize) -> Self {
        Self {
            size,
            slots: [None; 256],
            read: 0,
            write: 0,
        }
    }

    pub fn pointers(&self) -> (u16, u16) {
        (self.read, self.write)
    }

    pub fn push(&mut self, value: T) -> Result<u16, Error> {
        let next = self.size.next(self.write)?;
        if next == self.read {
            return Err(Error::Full);
        }
        self.slots[usize::from(next)] = Some(value);
        self.write = next;
        Ok(next)
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.read == self.write {
            return None;
        }
        self.read = (self.read + 1) % self.size.entries();
        self.slots[usize::from(self.read)].take()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    pub value: u32,
    pub codec: u8,
    pub unsolicited: bool,
}

impl Response {
    /// RIRB has no validity bit. Call only after observing a new RIRBWP slot
    /// and excluding overrun. Reserved extended bits and codec 15 are rejected.
    /// Zero and all-ones response payloads are not transport validity markers.
    pub fn decode(value: u32, extended: u32) -> Result<Self, Error> {
        if extended & !0x1f != 0 || extended & 15 == 15 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            value,
            codec: (extended & 15) as u8,
            unsolicited: extended & 16 != 0,
        })
    }

    pub fn solicited_for(self, codec: u8) -> bool {
        codec < 15 && self.codec == codec && !self.unsolicited
    }
}

/// A finite number of unsuccessful observations; the caller supplies time and
/// performs MMIO. A real driver must also enforce a monotonic wall-time deadline.
#[derive(Clone, Copy, Debug)]
pub struct WaitBudget {
    remaining: u32,
}

impl WaitBudget {
    pub fn new(observations: u32) -> Self {
        Self {
            remaining: observations,
        }
    }

    /// Each call consumes one observation, including a successful one.
    pub fn observe(&mut self, ready: bool) -> Result<bool, Error> {
        if self.remaining == 0 {
            return Err(Error::Timeout);
        }
        self.remaining -= 1;
        if ready {
            Ok(true)
        } else if self.remaining == 0 {
            Err(Error::Timeout)
        } else {
            Ok(false)
        }
    }
}

/// The payload type fixes the two HDA command encodings (12+8 or 4+16 bits).
#[derive(Clone, Copy, Debug)]
pub enum Verb {
    GetParameter(u8),
    SetStreamFormat(u16),
    SetAmpGainMute(u16),
    SetPinWidgetControl(u8),
    SetConnectionSelect(u8),
    SetChannelStreamId(u8),
    SetPowerState(u8),
}

impl Verb {
    pub fn encode(self, codec: u8, node: u8) -> Result<u32, Error> {
        if codec >= 15 || node > MAX_NODE_ID {
            return Err(Error::Invalid);
        }
        let body = match self {
            Self::GetParameter(v) => 0xf0000 | u32::from(v),
            Self::SetStreamFormat(v) => 0x20000 | u32::from(v),
            Self::SetAmpGainMute(v) => 0x30000 | u32::from(v),
            Self::SetPinWidgetControl(v) => 0x70700 | u32::from(v),
            Self::SetConnectionSelect(v) => 0x70100 | u32::from(v),
            Self::SetChannelStreamId(v) => 0x70600 | u32::from(v),
            Self::SetPowerState(v) => 0x70500 | u32::from(v),
        };
        Ok(u32::from(codec) << 28 | u32::from(node) << 20 | body)
    }
}

/// GET_PARAMETER(Node Count = 0x04), restricted to seven-bit command NIDs.
/// The exclusive end may be 128, but the starting node must be at most 127.
pub fn node_range(response: u32) -> Result<core::ops::Range<u16>, Error> {
    let start = ((response >> 16) & 255) as u16;
    let count = (response & 255) as u16;
    if start > u16::from(MAX_NODE_ID) || start + count > u16::from(MAX_NODE_ID) + 1 {
        return Err(Error::Invalid);
    }
    Ok(start..start + count)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetType {
    Dac,
    Adc,
    Mixer,
    Selector,
    Pin,
    Other(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetCaps(pub u32);

impl WidgetCaps {
    pub fn kind(self) -> WidgetType {
        match (self.0 >> 20) & 15 {
            0 => WidgetType::Dac,
            1 => WidgetType::Adc,
            2 => WidgetType::Mixer,
            3 => WidgetType::Selector,
            4 => WidgetType::Pin,
            n => WidgetType::Other(n as u8),
        }
    }
    pub fn stereo(self) -> bool {
        self.0 & 1 != 0
    }
    pub fn input_amp(self) -> bool {
        self.0 & 2 != 0
    }
    pub fn output_amp(self) -> bool {
        self.0 & 4 != 0
    }
    pub fn connections(self) -> bool {
        self.0 & (1 << 8) != 0
    }
    pub fn digital(self) -> bool {
        self.0 & (1 << 9) != 0
    }
    pub fn power_control(self) -> bool {
        self.0 & (1 << 10) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinConfig {
    pub connectivity: u8,
    pub location: u8,
    pub device: u8,
    pub connection: u8,
    pub color: u8,
    pub misc: u8,
    pub association: u8,
    pub sequence: u8,
}

impl PinConfig {
    pub fn decode(v: u32) -> Self {
        Self {
            connectivity: (v >> 30) as u8,
            location: ((v >> 24) & 63) as u8,
            device: ((v >> 20) & 15) as u8,
            connection: ((v >> 16) & 15) as u8,
            color: ((v >> 12) & 15) as u8,
            misc: ((v >> 8) & 15) as u8,
            association: ((v >> 4) & 15) as u8,
            sequence: (v & 15) as u8,
        }
    }
    /// Analog line out, speaker or headphones with a physical connection.
    pub fn analog_output(self) -> bool {
        self.connectivity != 1 && self.device <= 2
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmpCaps {
    pub offset: u8,
    pub steps: u8,
    /// Step size in quarter dB (encoded value plus one).
    pub step_quarter_db: u8,
    pub mute: bool,
}

impl AmpCaps {
    pub fn decode(v: u32) -> Self {
        Self {
            offset: (v & 127) as u8,
            steps: ((v >> 8) & 127) as u8,
            step_quarter_db: (((v >> 16) & 127) + 1) as u8,
            mute: v & (1 << 31) != 0,
        }
    }
}

pub struct Widget<'a> {
    pub node: u8,
    pub caps: WidgetCaps,
    /// Expanded connection-list entries: upstream source nodes, in codec order.
    /// The kernel must decode short/long entries and ranges before this call.
    pub inputs: &'a [u8],
    pub pin_config: PinConfig,
    /// GET_PARAMETER(Pin Capabilities = 0x0c); bit 4 is output capable.
    pub pin_caps: u32,
}

/// Find a topology path in signal direction, DAC first and analog output pin last.
/// This does not prove format support or program selectors/amps. Limits: 127 widgets,
/// 256 inputs each, no recursion, each node enqueued once. Cycles are harmless.
pub fn output_path(widgets: &[Widget<'_>], dac: u8) -> Result<Vec<u8>, Error> {
    if widgets.len() > usize::from(MAX_NODE_ID) || dac == 0 || dac > MAX_NODE_ID {
        return Err(Error::Invalid);
    }
    let mut index = [None; 128];
    for (i, w) in widgets.iter().enumerate() {
        if w.node == 0
            || w.node > MAX_NODE_ID
            || w.inputs.len() > 256
            || index[usize::from(w.node)].is_some()
        {
            return Err(Error::Invalid);
        }
        index[usize::from(w.node)] = Some(i);
    }
    for w in widgets {
        if w.inputs
            .iter()
            .any(|n| *n > MAX_NODE_ID || index[usize::from(*n)].is_none())
        {
            return Err(Error::Invalid);
        }
    }
    let start = index[usize::from(dac)].ok_or(Error::Invalid)?;
    if widgets[start].caps.kind() != WidgetType::Dac || widgets[start].caps.digital() {
        return Err(Error::Invalid);
    }
    let mut parent = [None; 128];
    parent[usize::from(dac)] = Some(dac);
    let mut queue = [0u8; 128];
    queue[0] = dac;
    let (mut read, mut write) = (0, 1);
    while read < write {
        let current = queue[read];
        read += 1;
        for w in widgets {
            if parent[usize::from(w.node)].is_some()
                || w.caps.digital()
                || !w.inputs.contains(&current)
                || !matches!(
                    w.caps.kind(),
                    WidgetType::Mixer | WidgetType::Selector | WidgetType::Pin
                )
            {
                continue;
            }
            parent[usize::from(w.node)] = Some(current);
            if w.caps.kind() == WidgetType::Pin {
                if w.pin_caps & 16 == 0 || !w.pin_config.analog_output() {
                    continue;
                }
                let mut path = Vec::new();
                path.try_reserve_exact(128).map_err(|_| Error::Allocation)?;
                let mut node = w.node;
                for _ in 0..128 {
                    path.push(node);
                    if node == dac {
                        path.reverse();
                        return Ok(path);
                    }
                    node = parent[usize::from(node)].ok_or(Error::Invalid)?;
                }
                return Err(Error::Invalid);
            }
            queue[write] = w.node;
            write += 1;
        }
    }
    Err(Error::NoRoute)
}

/// PCM, 48 kHz base, multiplier/divisor 1, 16-bit samples, two channels minus one.
pub const PCM_48K_16_STEREO: u16 = 0x0011;
pub const SAMPLE_RATE: u32 = 48_000;
pub const MAX_TONE_MS: u32 = 1_000;

/// A BDL entry serialized explicitly; no native struct layout or DMA ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BdlEntry([u8; 16]);

impl BdlEntry {
    /// Require 128-byte buffer alignment and whole stereo frames for this slice.
    /// The caller owns a live DMA allocation covering this entire address range.
    pub fn new(address: u64, bytes: u32, interrupt: bool, dma64: bool) -> Result<Self, Error> {
        let end = address
            .checked_add(u64::from(bytes))
            .ok_or(Error::Invalid)?;
        if address & 127 != 0
            || bytes == 0
            || !bytes.is_multiple_of(4)
            || (!dma64 && end > 1u64 << 32)
        {
            return Err(Error::Invalid);
        }
        let mut out = [0; 16];
        out[..8].copy_from_slice(&address.to_le_bytes());
        out[8..12].copy_from_slice(&bytes.to_le_bytes());
        out[12..16].copy_from_slice(&u32::from(interrupt).to_le_bytes());
        Ok(Self(out))
    }
    pub fn bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

const DMA_PAGE: usize = 4096;
const PCM_BYTES: usize = (SAMPLE_RATE as usize / 1000) * MAX_TONE_MS as usize * 4;
const TONE_BYTES: usize = (SAMPLE_RATE as usize / 1000) * 250 * 4;
const PCM_PAGES: usize = PCM_BYTES.div_ceil(DMA_PAGE);
// One extra fragment splits the page containing the tone/silence boundary.
const BDL_ENTRIES: usize = PCM_PAGES + 1;

/// Physical address metadata only; not a pointer, memory mapping or DMA authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaArea {
    pub address: u64,
    /// Used bytes. The whole containing page remains charged to HDA.
    pub bytes: usize,
}

/// Pure layout of the one-second fixture in the merged host Pool bookkeeping.
/// No memory access, publication, zeroing, runtime Region or automatic release.
#[derive(Debug)]
pub struct DmaLayout {
    first_page: usize,
    region: DmaArea,
    corb: DmaArea,
    rirb: DmaArea,
    bdl: DmaArea,
    pcm: DmaArea,
    dma64: bool,
}

impl DmaLayout {
    /// Reserve a single run using the actual HDA cap. Every failure leaves Pool
    /// unchanged; no fallible work follows a successful Pool allocation.
    ///
    /// `reservation_base` must numerically match the shared 1-MiB reservation:
    /// page aligned, at/above 1 MiB, and ending at/below 4 GiB even with 64OK.
    /// These checks cannot prove RAM backing or firmware/controller quiescence.
    pub fn reserve(
        pool: &mut Pool,
        reservation_base: u64,
        corb_size: RingSize,
        rirb_size: RingSize,
        dma64: bool,
    ) -> Result<Self, Error> {
        let end = reservation_base
            .checked_add((dma::PAGES * DMA_PAGE) as u64)
            .ok_or(Error::Invalid)?;
        let address_limit = if dma64 { u64::MAX } else { 1u64 << 32 };
        if reservation_base < 1 << 20
            || !reservation_base.is_multiple_of(DMA_PAGE as u64)
            || end > 1 << 32
            || end > address_limit
        {
            return Err(Error::Invalid);
        }
        let pages = 1 + PCM_PAGES;
        if pages > Owner::Hda.cap() {
            return Err(Error::Full);
        }
        let first_page = pool.alloc(Owner::Hda, pages).map_err(|e| match e {
            dma::Error::NoMemory => Error::Full,
            dma::Error::Invalid => Error::Invalid,
        })?;
        // Pool bounds first_page+pages by PAGES; the entire reservation's end
        // was checked above. All areas below fit the fixed 48-page profile.
        let base = reservation_base + (first_page * DMA_PAGE) as u64;
        Ok(Self {
            first_page,
            region: DmaArea {
                address: base,
                bytes: pages * DMA_PAGE,
            },
            corb: DmaArea {
                address: base,
                bytes: usize::from(corb_size.entries()) * 4,
            },
            rirb: DmaArea {
                address: base + 0x400,
                bytes: usize::from(rirb_size.entries()) * 8,
            },
            bdl: DmaArea {
                address: base + 0xc00,
                bytes: BDL_ENTRIES * 16,
            },
            pcm: DmaArea {
                address: base + DMA_PAGE as u64,
                bytes: PCM_BYTES,
            },
            dma64,
        })
    }

    pub fn first_page(&self) -> usize {
        self.first_page
    }
    pub fn pages(&self) -> usize {
        self.region.bytes / DMA_PAGE
    }
    pub fn region(&self) -> DmaArea {
        self.region
    }
    pub fn corb(&self) -> DmaArea {
        self.corb
    }
    pub fn rirb(&self) -> DmaArea {
        self.rirb
    }
    pub fn bdl(&self) -> DmaArea {
        self.bdl
    }
    pub fn pcm(&self) -> DmaArea {
        self.pcm
    }
    pub fn bdl_entries(&self) -> usize {
        BDL_ENTRIES
    }

    /// Page-local, 128-byte-aligned fragments. IOC marks the 250-ms boundary
    /// and the cyclic end; neither flag stops DMA. No position buffer is used.
    pub fn bdl_entry(&self, index: usize) -> Result<BdlEntry, Error> {
        if index >= BDL_ENTRIES {
            return Err(Error::Invalid);
        }
        let split_page = TONE_BYTES / DMA_PAGE;
        let offset = if index <= split_page {
            index * DMA_PAGE
        } else if index == split_page + 1 {
            TONE_BYTES
        } else {
            (index - 1) * DMA_PAGE
        };
        let mut end = ((offset / DMA_PAGE + 1) * DMA_PAGE).min(PCM_BYTES);
        if offset < TONE_BYTES {
            end = end.min(TONE_BYTES);
        }
        BdlEntry::new(
            self.pcm.address + offset as u64,
            (end - offset) as u32,
            end == TONE_BYTES || end == PCM_BYTES,
            self.dma64,
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Waveform {
    Square,
    Sine,
}

/// Interleaved signed 16-bit stereo, at most one second; zero Hz is silence.
/// This accepts Hz AFTER the HolyC Snd piano-key conversion. It is not a Snd ABI.
/// Reject non-finite, negative and above-Nyquist frequencies instead of aliasing.
pub fn tone(frequency: f64, duration_ms: u32, waveform: Waveform) -> Result<Vec<i16>, Error> {
    if !frequency.is_finite() || !(0.0..=24_000.0).contains(&frequency) || duration_ms > MAX_TONE_MS
    {
        return Err(Error::Invalid);
    }
    let frames = (duration_ms * (SAMPLE_RATE / 1000)) as usize;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(frames * 2)
        .map_err(|_| Error::Allocation)?;
    let mut phase = 0.0;
    for _ in 0..frames {
        let value = if frequency == 0.0 {
            0
        } else {
            match waveform {
                Waveform::Square => {
                    if phase < 0.5 {
                        8192
                    } else {
                        -8192
                    }
                }
                Waveform::Sine => {
                    // Odd Taylor polynomial on [-pi/2, pi/2], error < 4e-6.
                    let p = if phase < 0.5 { phase } else { phase - 1.0 };
                    let x = if p > 0.25 {
                        0.5 - p
                    } else if p < -0.25 {
                        -0.5 - p
                    } else {
                        p
                    };
                    let x = x * core::f64::consts::TAU;
                    let x2 = x * x;
                    let sin = x
                        * (1.0
                            + x2 * (-1.0 / 6.0
                                + x2 * (1.0 / 120.0 + x2 * (-1.0 / 5040.0 + x2 / 362880.0))));
                    (sin * 8192.0) as i16
                }
            }
        };
        samples.extend_from_slice(&[value, value]);
        phase += frequency / f64::from(SAMPLE_RATE);
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_and_parameter_fields() {
        let c = ControllerCaps::decode(0xa355, 0, 1, 0x8005);
        assert!(c.dma64);
        assert_eq!(
            (c.output_streams, c.input_streams, c.bidirectional_streams),
            (10, 3, 10)
        );
        assert_eq!(
            (c.serial_outputs, c.major, c.minor, c.codec_changes),
            (Some(4), 1, 0, 5)
        );
        assert_eq!(
            ControllerCaps::decode(6, 255, 255, 0xffff).serial_outputs,
            None
        );
        assert_eq!(node_range(0x00020004), Ok(2..6));
        assert_eq!(node_range(0x007f0001), Ok(127..128));
        assert_eq!(node_range(0x007e0002), Ok(126..128));
        assert_eq!(node_range(0x007f0002), Err(Error::Invalid));
        for start in [128u32, 255] {
            assert_eq!(node_range(start << 16), Err(Error::Invalid));
            assert_eq!(node_range(start << 16 | 1), Err(Error::Invalid));
        }
        assert_eq!(node_range(0x00010080), Err(Error::Invalid));
        assert_eq!(node_range(0x00ff0002), Err(Error::Invalid));
        assert_eq!(node_range(0), Ok(0..0));
        assert_eq!(node_range(u32::MAX), Err(Error::Invalid));
        let w = WidgetCaps(0x00400707);
        assert_eq!(w.kind(), WidgetType::Pin);
        assert!(
            w.stereo()
                && w.input_amp()
                && w.output_amp()
                && w.connections()
                && w.digital()
                && w.power_control()
        );
        assert_eq!(WidgetCaps(u32::MAX).kind(), WidgetType::Other(15));
        assert_eq!(
            PinConfig::decode(0x92345678),
            PinConfig {
                connectivity: 2,
                location: 0x12,
                device: 3,
                connection: 4,
                color: 5,
                misc: 6,
                association: 7,
                sequence: 8,
            }
        );
        assert!(!PinConfig::decode(0x40100000).analog_output());
        assert!(PinConfig::decode(0x90100000).analog_output());
        assert_eq!(
            AmpCaps::decode(0x801f4a20),
            AmpCaps {
                offset: 32,
                steps: 74,
                step_quarter_db: 32,
                mute: true
            }
        );
        assert_eq!(AmpCaps::decode(u32::MAX).step_quarter_db, 128);
    }

    #[test]
    fn verb_wire_words() {
        for (verb, expected) in [
            (Verb::GetParameter(9), 0x302f0009),
            (Verb::SetStreamFormat(PCM_48K_16_STEREO), 0x30220011),
            (Verb::SetAmpGainMute(0xb080), 0x3023b080),
            (Verb::SetPinWidgetControl(0x40), 0x30270740),
            (Verb::SetConnectionSelect(2), 0x30270102),
            (Verb::SetChannelStreamId(0x10), 0x30270610),
            (Verb::SetPowerState(0), 0x30270500),
        ] {
            assert_eq!(verb.encode(3, 2), Ok(expected));
            assert_eq!(verb.encode(15, 2), Err(Error::Invalid));
            assert_eq!(verb.encode(255, 2), Err(Error::Invalid));
            assert!(verb.encode(3, 0).is_ok());
            assert!(verb.encode(3, 127).is_ok());
            for node in 128..=255 {
                assert_eq!(verb.encode(3, node), Err(Error::Invalid));
            }
        }
        assert_eq!(Verb::SetAmpGainMute(0xffff).encode(14, 127), Ok(0xe7f3ffff));
        assert_eq!(
            Verb::SetAmpGainMute(0xffff).encode(14, 255),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn rings_full_empty_wrap_and_response_validity() {
        for size in [RingSize::Two, RingSize::Sixteen, RingSize::TwoFiftySix] {
            assert_eq!(RingSize::supported(0x10 << size.select_bits()), Ok(size));
            assert_eq!(size.next(size.entries()), Err(Error::Invalid));
            assert_eq!(size.next(u16::MAX), Err(Error::Invalid));
            let mut ring = Corb::new(size);
            assert_eq!(ring.pointers(), (0, 0));
            assert_eq!(ring.pop(), None);
            for cycle in 0..3 {
                for i in 0..size.entries() - 1 {
                    ring.push(u32::from(i) + cycle * 1000).unwrap();
                }
                let before = ring.pointers();
                assert_eq!(ring.push(99), Err(Error::Full));
                assert_eq!(ring.pointers(), before);
                for i in 0..size.entries() - 1 {
                    assert_eq!(ring.pop(), Some(u32::from(i) + cycle * 1000));
                }
                assert_eq!(ring.pop(), None);
                assert_eq!(ring.pointers().0, ring.pointers().1);
            }
        }
        assert_eq!(RingSize::supported(0x70), Ok(RingSize::TwoFiftySix));
        assert_eq!(RingSize::supported(3), Err(Error::Invalid));
        let mut rirb = Rirb::new(RingSize::Two);
        assert_eq!(rirb.pop(), None);
        let response = Response::decode(0, 3).unwrap();
        assert!(response.solicited_for(3));
        assert!(!response.solicited_for(2));
        assert_eq!(rirb.push(response), Ok(1));
        assert_eq!(rirb.pop(), Some(response));
        let unsolicited = Response::decode(u32::MAX, 0x13).unwrap();
        assert!(!unsolicited.solicited_for(3));
        assert_eq!(rirb.push(unsolicited), Ok(0));
        assert_eq!(rirb.pop(), Some(unsolicited));
        for ext in [15, 31, 32, u32::MAX] {
            assert_eq!(Response::decode(0, ext), Err(Error::Invalid));
        }
    }

    #[test]
    fn waits_expire_without_progress() {
        assert_eq!(WaitBudget::new(0).observe(true), Err(Error::Timeout));
        let mut wait = WaitBudget::new(2);
        assert_eq!(wait.observe(false), Ok(false));
        assert_eq!(wait.observe(false), Err(Error::Timeout));
        assert_eq!(wait.observe(true), Err(Error::Timeout));
        let mut wait = WaitBudget::new(2);
        assert_eq!(wait.observe(false), Ok(false));
        assert_eq!(wait.observe(true), Ok(true));
    }

    fn widget(node: u8, kind: u32, inputs: &[u8]) -> Widget<'_> {
        Widget {
            node,
            caps: WidgetCaps(kind << 20),
            inputs,
            pin_config: PinConfig::decode(0x90100010),
            pin_caps: 16,
        }
    }

    #[test]
    fn route_follows_reverse_connection_lists_and_bounds_cycles() {
        let mut graph = [
            widget(2, 0, &[]),
            widget(3, 3, &[4, 2]),
            widget(4, 2, &[3]),
            widget(5, 4, &[4]),
        ];
        assert_eq!(output_path(&graph, 2).unwrap(), [2, 3, 4, 5]);
        graph[3].pin_caps = 0;
        assert_eq!(output_path(&graph, 2), Err(Error::NoRoute));
        graph[3].pin_caps = 16;
        graph[3].pin_config = PinConfig::decode(0x40000000);
        assert_eq!(output_path(&graph, 2), Err(Error::NoRoute));
        graph[3].pin_config = PinConfig::decode(0x90100010);
        graph[1].caps.0 |= 1 << 9;
        assert_eq!(output_path(&graph, 2), Err(Error::NoRoute));
        assert_eq!(output_path(&graph, 9), Err(Error::Invalid));
        assert_eq!(output_path(&graph, 5), Err(Error::Invalid));
        graph[1].inputs = &[99];
        assert_eq!(output_path(&graph, 2), Err(Error::Invalid));
        graph[1].node = 2;
        assert_eq!(output_path(&graph, 2), Err(Error::Invalid));
        assert_eq!(output_path(&[], 0), Err(Error::Invalid));
        let too_many = [2; 257];
        assert_eq!(
            output_path(&[widget(2, 0, &too_many)], 2),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn maximum_graph_does_not_overflow_queue() {
        let mut graph = Vec::new();
        graph.push(widget(1, 0, &[]));
        for n in 2..=127 {
            graph.push(widget(n, 2, &[1]));
        }
        assert_eq!(output_path(&graph, 1), Err(Error::NoRoute));
        graph[126] = widget(127, 4, &[1]);
        assert_eq!(output_path(&graph, 1).unwrap(), [1, 127]);
        graph.push(widget(0, 4, &[1]));
        assert_eq!(output_path(&graph, 1), Err(Error::Invalid));
        graph.push(widget(1, 4, &[1]));
        assert_eq!(output_path(&graph, 1), Err(Error::Invalid));
    }

    #[test]
    fn topology_rejects_nodes_outside_command_nid() {
        let graph = [widget(127, 0, &[]), widget(2, 4, &[127])];
        assert_eq!(output_path(&graph, 127).unwrap(), [127, 2]);
        for node in [128, 255] {
            assert_eq!(output_path(&graph, node), Err(Error::Invalid));
            assert_eq!(
                output_path(&[widget(node, 0, &[]), widget(2, 4, &[node])], node),
                Err(Error::Invalid)
            );
            assert_eq!(
                output_path(&[widget(2, 0, &[]), widget(node, 4, &[2])], 2),
                Err(Error::Invalid)
            );
            assert_eq!(
                output_path(&[widget(2, 0, &[]), widget(3, 4, &[node])], 2),
                Err(Error::Invalid)
            );
        }
    }

    #[test]
    fn bdl_wire_layout_and_dma_boundaries() {
        let entry = BdlEntry::new(0x1234567800, 1920, true, true).unwrap();
        assert_eq!(
            entry.bytes(),
            &[
                0, 0x78, 0x56, 0x34, 0x12, 0, 0, 0, 0x80, 7, 0, 0, 1, 0, 0, 0
            ]
        );
        assert!(BdlEntry::new(0xffffff80, 128, false, false).is_ok());
        for (address, bytes, dma64) in [
            (1, 128, true),
            (0, 0, true),
            (0, 3, true),
            (0xffffff80, 132, false),
            (u64::MAX - 127, 128, true),
        ] {
            assert_eq!(
                BdlEntry::new(address, bytes, false, dma64),
                Err(Error::Invalid)
            );
        }
        assert_eq!(PCM_48K_16_STEREO, 17);
    }

    #[test]
    fn pcm_frequency_stereo_silence_and_duration() {
        let square = tone(1000.0, 10, Waveform::Square).unwrap();
        assert_eq!(square.len(), 960);
        assert!(square.as_chunks::<2>().0.iter().all(|v| v[0] == v[1]));
        assert!(square.iter().all(|v| v.abs() == 8192));
        let crossings = square
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| v[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|v| v[0] < 0 && v[1] > 0)
            .count();
        assert_eq!(crossings, 9);
        let sine = tone(1000.0, 10, Waveform::Sine).unwrap();
        assert!(sine.as_chunks::<2>().0.iter().all(|v| v[0] == v[1]));
        for (n, frame) in sine.as_chunks::<2>().0.iter().enumerate() {
            // The host's standard sine is an independent oracle for the approximation.
            let expected = (n as f64 * core::f64::consts::TAU / 48.0).sin() * 8192.0;
            assert!((f64::from(frame[0]) - expected).abs() <= 1.1);
        }
        for wave in [Waveform::Square, Waveform::Sine] {
            assert!(tone(0.0, 1000, wave).unwrap().iter().all(|v| *v == 0));
            assert!(tone(1000.0, 0, wave).unwrap().is_empty());
            assert_eq!(tone(1.0, MAX_TONE_MS + 1, wave), Err(Error::Invalid));
            assert_eq!(tone(1.0, u32::MAX, wave), Err(Error::Invalid));
            for f in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 24001.0] {
                assert_eq!(tone(f, 1, wave), Err(Error::Invalid));
            }
        }
    }

    #[test]
    fn dma_layout_ring_sizes_and_page_fit() {
        let sizes = [RingSize::Two, RingSize::Sixteen, RingSize::TwoFiftySix];
        for corb in sizes {
            for rirb in sizes {
                for dma64 in [false, true] {
                    let mut pool = Pool::new();
                    pool.alloc(Owner::Net, 1).unwrap();
                    let layout = DmaLayout::reserve(&mut pool, 1 << 20, corb, rirb, dma64).unwrap();
                    assert_eq!(layout.first_page(), 1);
                    assert_eq!(layout.pages(), 48);
                    assert_eq!(layout.pages(), Owner::Hda.cap());
                    assert_eq!(pool.used(Owner::Hda), 48);
                    let base = (1 << 20) + 4096;
                    assert_eq!(
                        layout.region(),
                        DmaArea {
                            address: base,
                            bytes: 196_608
                        }
                    );
                    assert_eq!(
                        layout.corb(),
                        DmaArea {
                            address: base,
                            bytes: usize::from(corb.entries()) * 4
                        }
                    );
                    assert_eq!(
                        layout.rirb(),
                        DmaArea {
                            address: base + 0x400,
                            bytes: usize::from(rirb.entries()) * 8
                        }
                    );
                    assert_eq!(
                        layout.bdl(),
                        DmaArea {
                            address: base + 0xc00,
                            bytes: 768
                        }
                    );
                    assert_eq!(
                        layout.pcm(),
                        DmaArea {
                            address: base + 4096,
                            bytes: 192_000
                        }
                    );
                    let areas = [layout.corb(), layout.rirb(), layout.bdl(), layout.pcm()];
                    for area in areas {
                        assert_eq!(area.address % 128, 0);
                        assert!(area.address >= base);
                        assert!(area.address + area.bytes as u64 <= base + 196_608);
                    }
                    for pair in areas.windows(2) {
                        assert!(pair[0].address + pair[0].bytes as u64 <= pair[1].address);
                    }
                    assert!(layout.bdl().address + layout.bdl().bytes as u64 <= base + 4096);
                    assert_eq!(
                        DmaLayout::reserve(&mut pool, 1 << 20, corb, rirb, dma64).unwrap_err(),
                        Error::Full
                    );
                    assert_eq!(pool.used(Owner::Hda), 48);
                }
            }
        }
    }

    #[test]
    fn dma_layout_bdl_coverage_and_ioc() {
        let mut pool = Pool::new();
        let layout = DmaLayout::reserve(
            &mut pool,
            1 << 20,
            RingSize::TwoFiftySix,
            RingSize::TwoFiftySix,
            false,
        )
        .unwrap();
        assert_eq!(layout.bdl_entries(), 48);
        assert!((2..=256).contains(&layout.bdl_entries()));
        let mut expected_address = layout.pcm().address;
        let mut total = 0;
        let mut ioc_offsets = Vec::new();
        for i in 0..layout.bdl_entries() {
            let entry = layout.bdl_entry(i).unwrap();
            let bytes = entry.bytes();
            let address = u64::from_le_bytes(bytes[..8].try_into().unwrap());
            let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(bytes[12..].try_into().unwrap());
            assert_eq!(address, expected_address);
            assert_eq!(address % 128, 0);
            assert!(length > 0 && length.is_multiple_of(4));
            assert_eq!(address / 4096, (address + length as u64 - 1) / 4096);
            assert_eq!(flags & !1, 0);
            expected_address += length as u64;
            total += length;
            if flags == 1 {
                ioc_offsets.push(total);
            }
            if i == 11 {
                assert_eq!(length, 2944);
            }
            if i == 12 {
                assert_eq!(length, 1152);
            }
            if i == 47 {
                assert_eq!(length, 3584);
            }
        }
        assert_eq!(total, layout.pcm().bytes);
        assert_eq!(ioc_offsets, [48_000, 192_000]);
        assert_eq!(
            expected_address + 512,
            layout.region().address + layout.region().bytes as u64
        );
        assert_eq!(
            tone(440.0, MAX_TONE_MS, Waveform::Square).unwrap().len() * 2,
            total
        );
        for index in [48, 256, usize::MAX] {
            assert_eq!(layout.bdl_entry(index), Err(Error::Invalid));
        }
    }

    #[test]
    fn dma_layout_shared_end_and_32_bit_boundary() {
        for dma64 in [false, true] {
            let base = (1u64 << 32) - dma::PAGES as u64 * 4096;
            let mut pool = Pool::new();
            for owner in Owner::ALL {
                if owner != Owner::Hda {
                    pool.alloc(owner, owner.cap()).unwrap();
                }
            }
            {
                let layout =
                    DmaLayout::reserve(&mut pool, base, RingSize::Two, RingSize::Sixteen, dma64)
                        .unwrap();
                assert_eq!(layout.first_page(), dma::PAGES - 48);
                assert_eq!(
                    layout.region().address + layout.region().bytes as u64,
                    1 << 32
                );
                assert_eq!(
                    layout.pcm().address + layout.pcm().bytes as u64,
                    (1 << 32) - 512
                );
                for i in 0..layout.bdl_entries() {
                    assert_eq!(&layout.bdl_entry(i).unwrap().bytes()[4..8], &[0; 4]);
                }
            }
            // Metadata going out of scope performs no Pool free or quarantine.
            for owner in Owner::ALL {
                assert_eq!(pool.used(owner), owner.cap());
            }
        }
    }

    #[test]
    fn dma_layout_invalid_inputs_leave_pool_unchanged() {
        for dma64 in [false, true] {
            for base in [
                0,
                (1 << 20) - 4096,
                (1 << 20) + 128,
                (1u64 << 32) - (dma::PAGES as u64 - 1) * 4096,
                1 << 32,
                u64::MAX - 4095,
                u64::MAX,
            ] {
                let mut pool = Pool::new();
                assert_eq!(
                    DmaLayout::reserve(&mut pool, base, RingSize::Two, RingSize::Two, dma64)
                        .unwrap_err(),
                    Error::Invalid
                );
                for owner in Owner::ALL {
                    assert_eq!(pool.used(owner), 0);
                }
                assert_eq!(pool.alloc(Owner::Net, 1), Ok(0));
            }
        }
    }

    #[test]
    fn dma_layout_owned_quarantined_and_fragmented_pages_fail_closed() {
        for quarantine in [false, true] {
            let mut pool = Pool::new();
            let first = pool.alloc(Owner::Hda, 1).unwrap();
            if quarantine {
                pool.quarantine(Owner::Hda, first, 1).unwrap();
            }
            assert_eq!(
                DmaLayout::reserve(&mut pool, 1 << 20, RingSize::Two, RingSize::Two, false)
                    .unwrap_err(),
                Error::Full
            );
            assert_eq!(pool.used(Owner::Hda), 1);
            assert_eq!(pool.alloc(Owner::Net, 1), Ok(1));
        }
        let mut pool = Pool::new();
        pool.alloc(Owner::Hda, 48).unwrap();
        let mut xhci_first = 0;
        for owner in Owner::ALL {
            if owner != Owner::Hda {
                let first = pool.alloc(owner, owner.cap()).unwrap();
                if owner == Owner::Xhci {
                    xhci_first = first;
                }
            }
        }
        // Pure host bookkeeping: create 48 free pages with no 48-page run.
        pool.free(Owner::Hda, 0, 48).unwrap();
        pool.free(Owner::Xhci, xhci_first + 5, 1).unwrap();
        assert_eq!(pool.alloc(Owner::Xhci, 1), Ok(0));
        assert_eq!(
            DmaLayout::reserve(
                &mut pool,
                1 << 20,
                RingSize::TwoFiftySix,
                RingSize::TwoFiftySix,
                true
            )
            .unwrap_err(),
            Error::Full
        );
        assert_eq!(pool.used(Owner::Hda), 0);
        for owner in Owner::ALL {
            if owner != Owner::Hda {
                assert_eq!(pool.used(owner), owner.cap());
            }
        }
    }
}
