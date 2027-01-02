//! Hardware-free integration harness for rgb-master.
//!
//! Each fake records the writes that would have reached real hardware.
//! Scenarios drive the real `rgb-masterd` (and the UI intent workers) and
//! then run shared invariants over those recordings.

pub mod coolercontrol;
pub mod hidraw;
pub mod hwmon;
pub mod invariants;
pub mod lianli;
pub mod openrgb;
pub mod recorder;
pub mod scenario;
pub mod world;

pub use coolercontrol::FakeCoolerControl;
pub use hidraw::FakeHidraw;
pub use hwmon::FakeHwmon;
pub use invariants::{check_invariants, InvariantReport};
pub use lianli::{FakeLianLi, DEVICE_ID};
pub use openrgb::FakeOpenRgb;
pub use recorder::{Recorder, WriteEvent};
pub use scenario::{run_named_scenarios, Scenario};
pub use world::World;
