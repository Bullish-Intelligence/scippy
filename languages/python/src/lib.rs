//! The Python language pack.
//!
//! The pack is the data folder `pack/`. Its project model, manifest reading, syntax repair, and
//! symbol naming are in `model`, `manifest`, and `repair`. `PythonScippyPack` is the one Python
//! pack of the CLI.

mod data;
mod manifest;
mod model;
mod repair;
mod scippy;

pub use scippy::PythonScippyPack;
