// SPDX-License-Identifier: GPL-3.0-only
//! Platform support for the `armv7-ihu-ce7` target that the Rust port needs but the base host
//! does not provide. These modules bind WinCE OS primitives directly from Rust (via SDK-generated
//! import libraries), so they are reusable by any Rust+Slint IHU app, not one-off C++ shims.

pub mod net;
