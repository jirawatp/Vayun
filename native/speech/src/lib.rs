//! Voice activity and local command recognition.
//! No audio device, network, user preferences or cloud model is opened here.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod budget;
pub mod detector;
#[cfg(windows)]
mod loader;
pub mod normalize;
pub mod numbers;
#[cfg(windows)]
mod onnx;
pub mod overlap;
pub mod policy;
#[cfg(windows)]
pub mod sherpa;
pub mod t2s;
pub mod uppercase;
mod words;
