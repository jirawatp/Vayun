//! Voice activity and local command recognition, independent of Python.
//! No audio device, network, user preferences or cloud model is opened here.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(windows)]
mod abi;
pub mod budget;
#[cfg(windows)]
mod budget_abi;
pub mod detector;
#[cfg(windows)]
mod intent_abi;
#[cfg(windows)]
mod loader;
pub mod normalize;
pub mod numbers;
pub mod overlap;
#[cfg(windows)]
mod playback_abi;
pub mod policy;
#[cfg(windows)]
pub mod sherpa;
pub mod t2s;
pub mod uppercase;
mod words;
