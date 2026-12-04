//! Shared Android video decoding and frame utilities.

#[cfg(target_os = "android")]
pub(crate) mod frame_conversion;
#[cfg(target_os = "android")]
mod frames;
#[cfg(target_os = "android")]
pub(crate) mod image_stream;
#[cfg(target_os = "android")]
mod video_frame;

#[cfg(target_os = "android")]
use std::panic::{AssertUnwindSafe, catch_unwind};

#[cfg(target_os = "android")]
pub(crate) use frames::NdkFrameReaders;
#[cfg(target_os = "android")]
pub use video_frame::AndroidVideoFrame;
#[cfg(target_os = "android")]
pub(crate) use video_frame::DecodedFacts;

/// Runs `body`, the body of a callback the NDK calls, and aborts the process if it panics, once
/// the panic hook has printed the panic: the camera service's frames were never built to be
/// unwound.
#[cfg(target_os = "android")]
fn abort_on_panic<R>(body: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| std::process::abort())
}
