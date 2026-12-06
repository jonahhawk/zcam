//! ZCAM machining engine as a library: used by the standalone app and, through the
//! C interface in `ffi`, by the Rhino plugin (zcam_core.dll).

pub mod data;
pub mod data_tables;
pub mod dexel;
pub mod ffi;
pub mod geom;
pub mod icons;
pub mod model;
pub mod ops2d;
pub mod ops3d;
pub mod post;
pub mod sim;
pub mod toolpath;
