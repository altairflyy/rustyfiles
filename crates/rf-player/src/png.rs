//! QuickTime's PNG codec (`png `): every sample of the video track is a whole PNG picture. After
//! Effects and Premiere export animation with an alpha channel this way. FilmCraft reads the track
//! but has no decoder for it, and Windows' Media Foundation cannot play it either (it played the
//! sound behind a black window), so each sample is decoded by Windows' own PNG decoder (WIC).

use std::sync::Once;

use filmcraft_codecs::{CodecError, DecodedFrame, VideoDecoder};
use filmcraft_frame::VideoFrame;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

/// Adds the decoder to FilmCraft's (once; before a file is opened).
pub(crate) fn register() {
    static ONCE: Once = Once::new();
    // (a closure that captures nothing is FilmCraft's `fn(&SampleEntry)` without naming the
    // container crate's type)
    ONCE.call_once(|| filmcraft_codecs::register_video_decoder(|e| (e.format.0 == *b"png ").then(|| Ok(Box::new(PngDecoder) as Box<dyn VideoDecoder>))));
}

struct PngDecoder;

impl VideoDecoder for PngDecoder {
    fn decode(&mut self, sample: &[u8], pts: i64) -> filmcraft_codecs::Result<Vec<DecodedFrame>> {
        let (w, h, rgba) = decode(sample).map_err(|e| CodecError::Decode(format!("PNG: {e}")))?;
        Ok(vec![DecodedFrame { pts, frame: VideoFrame::rgba8(w, h, rgba), draft: false }])
    }
    fn flush(&mut self) -> Vec<DecodedFrame> {
        Vec::new()
    }
    fn reset(&mut self) {}
    fn name(&self) -> &str {
        "PNG"
    }
    fn intra_only(&self) -> bool {
        true
    }
}

thread_local! {
    /// The decoding thread's WIC factory (a COM object stays on the thread that made it).
    static FACTORY: Option<IWICImagingFactory> = unsafe {
        // FilmCraft's worker threads have no apartment yet (one that has keeps its own)
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()
    };
}

/// Hard cap on decoded RGBA PNG frame dimensions / buffer size (256 MiB) to stop malformed IHDR OOMs.
const MAX_PNG_DIM: u32 = 16_384;
const MAX_PNG_BYTES: usize = 256 * 1024 * 1024;

fn checked_rgba_layout(w: u32, h: u32) -> Option<(u32, usize)> {
    if w == 0 || h == 0 || w > MAX_PNG_DIM || h > MAX_PNG_DIM {
        return None;
    }
    let stride = w.checked_mul(4)?;
    let total = (stride as usize).checked_mul(h as usize)?;
    (total <= MAX_PNG_BYTES).then_some((stride, total))
}

/// One PNG picture as 8-bit RGBA (alpha not premultiplied), any bit depth or colour type.
fn decode(png: &[u8]) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    let Some(f) = FACTORY.with(|f| f.clone()) else { return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)) };
    unsafe {
        let stream = f.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let Some((stride, total)) = checked_rgba_layout(w, h) else {
            return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG));
        };
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut data = vec![0u8; total];
        conv.CopyPixels(std::ptr::null(), stride, &mut data)?;
        Ok((w, h, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×1 RGBA PNG: an opaque red pixel and a half transparent green one.
    const TWO_PIXELS: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0xF4, 0x22, 0x7F, 0x8A, 0x00, 0x00, 0x00, 0x0F, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0xF8, 0xCF,
        0xC0, 0xF0, 0x1F, 0x08, 0x1B, 0x00, 0x10, 0x79, 0x03, 0x7E, 0xC4, 0x18, 0x72, 0x90, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
        0x42, 0x60, 0x82,
    ];

    #[test]
    fn decodes_a_sample_to_straight_rgba() {
        let mut d = PngDecoder;
        let out = d.decode(TWO_PIXELS, 7).unwrap();
        assert_eq!(out.len(), 1);
        let f = &out[0].frame;
        assert_eq!((f.width, f.height, out[0].pts), (2, 1, 7));
        let filmcraft_frame::PixelData::Rgba8(px) = &f.data else { panic!("not RGBA") };
        assert_eq!(&px[..], &[255, 0, 0, 255, 0, 255, 0, 128]);
    }

    #[test]
    fn a_broken_sample_is_an_error() {
        assert!(PngDecoder.decode(&TWO_PIXELS[..40], 0).is_err());
    }

    #[test]
    fn rejects_oversized_or_wrapping_png_dimensions() {
        assert_eq!(checked_rgba_layout(2, 1), Some((8, 8)));
        assert_eq!(checked_rgba_layout(0, 10), None);
        assert_eq!(checked_rgba_layout(0x4000_0001, 1), None);
        assert_eq!(checked_rgba_layout(16_384, 16_384), None);
    }
}
