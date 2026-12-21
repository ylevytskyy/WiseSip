//! Video for WiseSip calls: the synthetic camera, the counter reader and the sans-IO video stream.

#![forbid(unsafe_code)]

mod camera;
mod convert;
mod loss;
mod stream;

pub use camera::{Camera, read_counter};
pub use convert::{ConvertError, Picture, PixelFormat, Rotation, copy_frame, to_frame};
pub use stream::{DecodedPicture, VideoError, VideoStats, VideoStream, VideoStreamConfig};
pub use wisesip_h264::Frame;
