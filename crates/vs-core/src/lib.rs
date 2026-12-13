//! Platform-independent core of Visual Search.
//!
//! Nothing in this crate touches the operating system: it must compile for
//! desktop targets today and for Android/iOS (through UniFFI) later. Anything
//! OS-specific is expressed as a trait in [`platform`] and implemented in the
//! `vs-platform` crate.
//!
//! Types marked with the `codegen` derives are the cross-language contracts:
//! `cargo xtask codegen` exports them to `shared/contracts/` as TypeScript and
//! JSON Schema.

#![forbid(unsafe_code)]

pub mod actions;
pub mod engines;
pub mod geometry;
pub mod handoff;
pub mod image_prep;
pub mod platform;
pub mod settings;
pub mod translate;

mod template;
