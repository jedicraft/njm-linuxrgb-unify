//! Delta frame writer: only changed keys, g810-led batched packets, then commit.

use crate::keys::{KeyAddr, KeyGroup};
use crate::protocol::{
    commit_packet, encode_key_colors, native_effect_packet, EffectPart, NativeEffect,
};
use crate::transport::HidTransport;
use rgb_core::color::Rgb;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    pub frames: u64,
    pub writes: u64,
    pub skipped_idle: u64,
    pub last_changed_keys: usize,
    pub last_reports: usize,
}

/// Tracks the last committed frame and writes only the keys that changed.
pub struct FrameWriter<T: HidTransport> {
    transport: T,
    last: BTreeMap<KeyAddr, Rgb>,
    logo: Option<Rgb>,
    pub stats: FrameStats,
}

impl<T: HidTransport> FrameWriter<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            last: BTreeMap::new(),
            logo: None,
            stats: FrameStats::default(),
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Leave onboard Cycle/Breathing, then paint a full per-key base layer.
    ///
    /// Hardware modes keep running on the keyboard MCU. Per-key `0x12` packets
    /// are ignored until keys and logo are switched back to native Static.
    pub fn apply_base(
        &mut self,
        keys: &BTreeMap<KeyAddr, Rgb>,
        logo: Rgb,
    ) -> crate::error::Result<usize> {
        let exit = [
            native_effect_packet(NativeEffect::Static, EffectPart::Keys, logo, 0).to_vec(),
            native_effect_packet(NativeEffect::Static, EffectPart::Logo, logo, 0).to_vec(),
            commit_packet().to_vec(),
        ];
        self.transport.write_reports_fast(&exit)?;
        self.last.clear();
        self.logo = None;
        let painted = self.push_frame(keys, Some(logo))?;
        Ok(exit.len() + painted)
    }

    /// Write changed keys. Returns the number of HID reports sent, including commit.
    /// Idle frames (no color change) send nothing.
    pub fn push_frame(
        &mut self,
        keys: &BTreeMap<KeyAddr, Rgb>,
        logo: Option<Rgb>,
    ) -> crate::error::Result<usize> {
        self.stats.frames += 1;
        let mut changed: Vec<(KeyAddr, Rgb)> = Vec::new();
        for (addr, color) in keys {
            if self.last.get(addr) != Some(color) {
                changed.push((*addr, *color));
            }
        }
        let logo_changed = logo.is_some() && logo != self.logo;
        if changed.is_empty() && !logo_changed {
            self.stats.skipped_idle += 1;
            self.stats.last_changed_keys = 0;
            self.stats.last_reports = 0;
            return Ok(0);
        }

        let mut batch = Vec::new();
        if logo_changed {
            if let Some(color) = logo {
                batch.push(
                    native_effect_packet(NativeEffect::Static, EffectPart::Logo, color, 0).to_vec(),
                );
                self.logo = Some(color);
            }
        }
        if !changed.is_empty() {
            batch.extend(encode_key_colors(&changed));
            for (addr, color) in &changed {
                self.last.insert(*addr, *color);
            }
        }
        batch.push(commit_packet().to_vec());
        let reports = batch.len();
        self.transport.write_reports_fast(&batch)?;
        self.stats.writes += 1;
        self.stats.last_changed_keys = changed.len();
        self.stats.last_reports = reports;
        Ok(reports)
    }
}

/// Hard cap for reactive HID writes. 16/s is one write every 62.5 ms: enough
/// for a visible fade, and low enough that the shared G512 USB interface still
/// has room for key reports. Fade frames are coalesced to the latest colors.
pub const MAX_REACTIVE_WRITES_PER_SEC: u32 = 16;

#[derive(Debug, Clone)]
pub struct WritePacer {
    min_interval: Duration,
    last_write: Option<Instant>,
    pending: bool,
}

impl WritePacer {
    pub fn new(max_per_sec: u32) -> Self {
        let max_per_sec = max_per_sec.max(1);
        Self {
            min_interval: Duration::from_millis(u64::from(1000 / max_per_sec)),
            last_write: None,
            pending: false,
        }
    }

    pub fn note_change(&mut self) {
        self.pending = true;
    }

    pub fn take_ready(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        if let Some(last) = self.last_write {
            if now.saturating_duration_since(last) < self.min_interval {
                return false;
            }
        }
        self.pending = false;
        self.last_write = Some(now);
        true
    }
}

/// Count packets a delta would produce without writing. Used by tests.
pub fn delta_report_count(changed_keys: usize, changed_indicators: usize) -> usize {
    let mut reports = 0;
    if changed_keys > 0 {
        reports += changed_keys.div_ceil(14);
    }
    if changed_indicators > 0 {
        reports += changed_indicators.div_ceil(14);
    }
    if reports > 0 {
        reports += 1; // commit
    }
    reports
}

pub fn split_changed(
    last: &BTreeMap<KeyAddr, Rgb>,
    next: &BTreeMap<KeyAddr, Rgb>,
) -> (usize, usize) {
    let mut keys = 0;
    let mut indicators = 0;
    for (addr, color) in next {
        if last.get(addr) != Some(color) {
            match addr.group() {
                KeyGroup::Indicators => indicators += 1,
                KeyGroup::Keys => keys += 1,
                _ => {}
            }
        }
    }
    (keys, indicators)
}
