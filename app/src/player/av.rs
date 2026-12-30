//! The picture and the sound, through `AVFoundation`. The bindings mark most of
//! Apple's calls `unsafe`: they all sit here, and the compiler refuses them
//! anywhere else in the workspace.
#![allow(unsafe_code)]

use std::ptr::{self, NonNull};

use dispatch2::DispatchQueue;
use nsh_platform_macos::{
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::ProtocolObject},
    objc2_app_kit::{NSAutoresizingMaskOptions, NSView},
    objc2_foundation::{NSPoint, NSRect, NSSize},
};
use objc2_av_foundation::{
    AVAudioTimePitchAlgorithmTimeDomain, AVQueuedSampleBufferRendering, AVQueuedSampleBufferRenderingStatus, AVSampleBufferAudioRenderer,
    AVSampleBufferDisplayLayer, AVSampleBufferRenderSynchronizer, AVSampleBufferVideoRenderer,
};
use objc2_core_audio_types::{AudioStreamBasicDescription, kAudioFormatMPEG4AAC};
use objc2_core_foundation::{CFArray, CFBoolean, CFMutableDictionary, CFRetained, CFString, Type};
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime, CMTimeFlags,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag, kCMSampleAttachmentKey_NotSync,
};

use crate::demux::{AudioFormat, Frame, VideoFormat};

fn time(seconds: f64) -> CMTime {
    #[allow(clippy::cast_possible_truncation, reason = "ticks of a stream's clock, far below i64's range")]
    let value = (seconds * 90_000.0).round() as i64;
    CMTime { value, timescale: 90_000, flags: CMTimeFlags::Valid, epoch: 0 }
}

/// Runs `f` where the last reference to a player may be dropped.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(f);
}

/// Nothing to load ahead: a player starts at once.
pub fn warm_up() {}

pub fn ready() -> bool {
    true
}

/// The view of the picture, which can move from a [`Host`] to another.
#[derive(Clone)]
pub struct Picture(Retained<NSView>);

/// The view a player gives the interface, around its picture.
pub struct Host(Retained<NSView>, Picture);

impl Host {
    fn around(picture: Picture) -> Self {
        #[allow(clippy::expect_used, reason = "NSH makes every native view on the main thread")]
        let main = MainThreadMarker::new().expect("a view is made on the main thread");
        let view = NSView::initWithFrame(NSView::alloc(main), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0)));
        let host = Self(view, picture);
        host.fill();
        host
    }

    /// Shows `picture`, taken from the host it is in, in place of its own.
    pub fn show(&mut self, picture: Picture) {
        self.1.0.removeFromSuperview();
        self.1 = picture;
        self.fill();
    }

    fn fill(&self) {
        let picture = &self.1.0;
        picture.setFrame(self.0.bounds());
        picture.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        self.0.addSubview(picture);
    }

    pub fn picture(&self) -> Picture {
        self.1.clone()
    }

    pub fn view(&self) -> Retained<NSView> {
        self.0.clone()
    }
}

/// What the decoder needs to know before the first frame.
pub struct Format(CFRetained<CMFormatDescription>);

impl Format {
    pub fn video(f: &VideoFormat) -> Option<Self> {
        let sets: [NonNull<u8>; 2] = [NonNull::from(f.sps.as_slice()).cast(), NonNull::from(f.pps.as_slice()).cast()];
        let sizes = [f.sps.len(), f.pps.len()];
        let mut out = ptr::null();
        // SAFETY: two parameter sets and their sizes, 4-byte NAL lengths in the
        // samples, and a result we own.
        unsafe {
            let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                sets.len(),
                NonNull::from(&sets).cast(),
                NonNull::from(&sizes).cast(),
                4,
                NonNull::from(&mut out),
            );
            Some(Self(owned(status, out.cast_mut())?))
        }
    }

    pub fn audio(f: &AudioFormat) -> Option<Self> {
        let mut description = AudioStreamBasicDescription {
            mSampleRate: f64::from(f.sample_rate),
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 1024,
            mBytesPerFrame: 0,
            mChannelsPerFrame: u32::from(f.channels),
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut out = ptr::null();
        // SAFETY: the ES_Descriptor is AAC's magic cookie, passed with its
        // size, and we own the result.
        unsafe {
            let status = CMAudioFormatDescriptionCreate(
                None,
                NonNull::from(&mut description),
                0,
                ptr::null(),
                f.cookie.len(),
                f.cookie.as_ptr().cast(),
                None,
                NonNull::from(&mut out),
            );
            Some(Self(owned(status, out.cast_mut())?))
        }
    }
}

/// The object a `CoreMedia` `Create` function made, or None if it failed.
///
/// # Safety
///
/// `out` is null, or a reference that `Create` function gave us to own.
unsafe fn owned<T: Type>(status: i32, out: *mut T) -> Option<CFRetained<T>> {
    let out = NonNull::new(out).filter(|_| status == 0)?;
    // SAFETY: the caller's promise.
    Some(unsafe { CFRetained::from_raw(out) })
}

/// The frames' bytes, one after the other, in memory `CoreMedia` owns.
fn block(frames: &[&Frame]) -> Option<CFRetained<CMBlockBuffer>> {
    let total = frames.iter().map(|f| f.data.len()).sum();
    let mut out = ptr::null_mut();
    // SAFETY: CoreMedia allocates `total` bytes and we own the result.
    let block = unsafe {
        let status =
            CMBlockBuffer::create_with_memory_block(None, ptr::null_mut(), total, None, ptr::null(), 0, total, kCMBlockBufferAssureMemoryNowFlag, NonNull::from(&mut out));
        owned(status, out)?
    };
    let mut at = 0;
    for f in frames {
        // SAFETY: `data` holds that many bytes; CoreMedia checks the room left.
        let status = unsafe { CMBlockBuffer::replace_data_bytes(NonNull::from(f.data.as_slice()).cast(), &block, at, f.data.len()) };
        if status != 0 {
            return None;
        }
        at += f.data.len();
    }
    Some(block)
}

/// Frames as one sample buffer, `shift` seconds later than their own times.
fn samples(frames: &[&Frame], format: &Format, shift: f64) -> Option<CFRetained<CMSampleBuffer>> {
    let block = block(frames)?;
    let timing: Vec<CMSampleTimingInfo> = frames
        .iter()
        .map(|f| CMSampleTimingInfo {
            duration: time(f.duration),
            presentationTimeStamp: time(f.pts + shift),
            decodeTimeStamp: time(f.dts + shift),
        })
        .collect();
    let sizes: Vec<usize> = frames.iter().map(|f| f.data.len()).collect();
    let count = isize::try_from(frames.len()).ok()?;
    let mut out = ptr::null_mut();
    // SAFETY: one time and one size per frame, and a result we own.
    let buffer = unsafe {
        let status = CMSampleBuffer::create_ready(None, Some(&block), Some(&format.0), count, count, timing.as_ptr(), count, sizes.as_ptr(), NonNull::from(&mut out));
        owned(status, out)?
    };
    if let [frame] = frames
        && frame.video
        && !frame.sync
    {
        mark_not_sync(&buffer);
    }
    Some(buffer)
}

/// Tells the decoder it cannot start on this frame.
fn mark_not_sync(buffer: &CMSampleBuffer) {
    // SAFETY: CoreMedia documents an array of mutable dictionaries, keyed by
    // strings, with a boolean for this key. Nothing else holds this buffer yet.
    unsafe {
        let Some(all) = buffer.sample_attachments_array(true) else { return };
        let all: &CFArray<CFMutableDictionary<CFString, CFBoolean>> = all.cast_unchecked();
        if let Some(first) = all.get(0) {
            first.set(kCMSampleAttachmentKey_NotSync, CFBoolean::new(true));
        }
    }
}

/// The video and audio renderers on one clock.
pub struct Output {
    /// Kept for as long as its renderer is used.
    layer: Retained<AVSampleBufferDisplayLayer>,
    video: Retained<AVSampleBufferVideoRenderer>,
    audio: Retained<AVSampleBufferAudioRenderer>,
    clock: Retained<AVSampleBufferRenderSynchronizer>,
}

// SAFETY: the renderers and the synchronizer may be used from any thread. The
// layer is only kept, and the last `Output` is dropped on the main thread.
unsafe impl Send for Output {}
// SAFETY: as above.
unsafe impl Sync for Output {}

impl Output {
    /// The renderers, and what shows the picture.
    pub fn new() -> (Self, Host) {
        #[allow(clippy::expect_used, reason = "NSH makes every native view on the main thread")]
        let main = MainThreadMarker::new().expect("a view is made on the main thread");
        // SAFETY: plain constructors and setup, on the main thread.
        let output = unsafe {
            let layer = AVSampleBufferDisplayLayer::new();
            let video = layer.sampleBufferRenderer();
            let audio = AVSampleBufferAudioRenderer::new();
            // Keep sound locked to the picture during the 1.05× catch-up.
            if let Some(algorithm) = AVAudioTimePitchAlgorithmTimeDomain {
                audio.setAudioTimePitchAlgorithm(algorithm);
            }
            let clock = AVSampleBufferRenderSynchronizer::new();
            clock.addRenderer(ProtocolObject::from_ref(&*video));
            clock.addRenderer(ProtocolObject::from_ref(&*audio));
            Self { layer, video, audio, clock }
        };
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0));
        let view = NSView::initWithFrame(NSView::alloc(main), frame);
        view.setLayer(Some(&output.layer));
        view.setWantsLayer(true);
        if std::env::var_os("SECOUSSE_MUTE").is_some() {
            output.set_muted(true);
        }
        (output, Host::around(Picture(view)))
    }

    /// Decodes and shows a video frame at its time.
    pub fn show(&self, frame: &Frame, format: &Format, shift: f64) {
        if let Some(buffer) = samples(&[frame], format, shift) {
            // SAFETY: a complete buffer, which the renderer retains.
            unsafe { self.video.enqueueSampleBuffer(&buffer) };
        }
    }

    /// Plays audio frames at their time.
    pub fn play(&self, frames: &[&Frame], format: &Format, shift: f64) {
        if let Some(buffer) = samples(frames, format, shift) {
            // SAFETY: as `show`.
            unsafe { self.audio.enqueueSampleBuffer(&buffer) };
        }
    }

    /// Nothing to open ahead: the renderers decode what they are given.
    #[allow(clippy::unused_self, reason = "the same interface on every system")]
    pub fn prepare(&self, _at: f64) {}

    /// Drops what is queued.
    pub fn flush(&self) {
        // SAFETY: allowed at any time.
        unsafe {
            self.video.flush();
            self.audio.flush();
        }
    }

    /// The clock's time, in seconds.
    pub fn clock(&self) -> f64 {
        // SAFETY: reads a value.
        let t = unsafe { self.clock.currentTime() };
        #[allow(clippy::cast_precision_loss, reason = "a stream's clock, far below 2^52 ticks")]
        let ticks = t.value as f64;
        ticks / f64::from(t.timescale.max(1))
    }

    pub fn rate(&self) -> f32 {
        // SAFETY: reads a value.
        unsafe { self.clock.rate() }
    }

    /// Runs the clock at `rate`, from `at` seconds when given.
    pub fn set_rate(&self, rate: f32, at: Option<f64>) {
        // SAFETY: a rate of 0 or about 1, and a valid time.
        unsafe {
            match at {
                Some(at) => self.clock.setRate_time(rate, time(at)),
                None => self.clock.setRate(rate),
            }
        }
    }

    pub fn set_muted(&self, on: bool) {
        // SAFETY: sets a value.
        unsafe { self.audio.setMuted(on) };
    }

    /// From 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        // SAFETY: sets a value.
        unsafe { self.audio.setVolume(volume) };
    }

    /// The video decoder failed: only a flush brings the picture back.
    pub fn failed(&self) -> bool {
        // SAFETY: reads a value.
        unsafe { self.video.status() == AVQueuedSampleBufferRenderingStatus::Failed }
    }

    /// The video decoder waits for a flush, after sleep for example.
    pub fn needs_flush(&self) -> bool {
        // SAFETY: reads a value.
        unsafe { self.video.requiresFlushToResumeDecoding() }
    }

    /// Unknown here: the renderer does not say.
    #[allow(clippy::unused_self, reason = "the same interface on every system")]
    pub fn shown(&self) -> Option<u32> {
        None
    }

    /// Why the video decoder failed.
    pub fn error(&self) -> Option<String> {
        // SAFETY: reads a value.
        unsafe { self.video.error() }.map(|e| e.localizedDescription().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(video: bool, sync: bool, at: f64) -> Frame {
        Frame { video, sync, pts: at, dts: at, duration: 0.02, data: vec![0, 0, 0, 1, 9] }
    }

    fn not_sync(buffer: &CMSampleBuffer) -> bool {
        // SAFETY: as `mark_not_sync`.
        unsafe {
            let Some(all) = buffer.sample_attachments_array(false) else { return false };
            let all: &CFArray<CFMutableDictionary<CFString, CFBoolean>> = all.cast_unchecked();
            all.get(0).and_then(|d| d.get(kCMSampleAttachmentKey_NotSync)).is_some_and(|b| b.as_bool())
        }
    }

    #[test]
    fn makes_sample_buffers() {
        // A 1280x720 High profile stream's parameter sets.
        let video = VideoFormat {
            sps: vec![0x67, 0x64, 0x00, 0x1f, 0xac, 0xd9, 0x40, 0x50, 0x05, 0xbb, 0x01, 0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0xc0, 0xf1, 0x83, 0x19, 0x60],
            pps: vec![0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0],
        };
        let format = Format::video(&video).unwrap();
        let key = samples(&[&frame(true, true, 1.0)], &format, 2.0).unwrap();
        let delta = samples(&[&frame(true, false, 1.02)], &format, 2.0).unwrap();
        assert!(!not_sync(&key));
        assert!(not_sync(&delta));
        // SAFETY: reads values of a valid buffer.
        unsafe {
            assert_eq!(key.num_samples(), 1);
            assert_eq!(key.total_sample_size(), 5);
            assert_eq!({ key.presentation_time_stamp().value }, 270_000);
        }

        let audio = AudioFormat { sample_rate: 48_000, channels: 2, cookie: Vec::new() };
        let format = Format::audio(&audio).unwrap();
        let (a, b) = (frame(false, true, 0.0), frame(false, true, 0.02));
        let both = samples(&[&a, &b], &format, 0.0).unwrap();
        // SAFETY: as above.
        assert_eq!(unsafe { both.num_samples() }, 2);
    }

    #[test]
    fn refuses_broken_parameter_sets() {
        assert!(Format::video(&VideoFormat { sps: vec![1, 2, 3], pps: vec![4] }).is_none());
    }
}
