// Modified by Longbridge for gpui-fast.
//! GPU-written textures sampled directly by the ordinary sprite pipeline.
//!
//! The context owns the lookup table; the producer owns each entry through
//! `WgpuDynamicTexture`. No GPU objects enter GPUI's process-wide upload
//! backend, so browser handles stay on their browser thread too.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use anyhow::{Context as _, Result};
use gpui::{
    Bounds, DevicePixels, DynamicTexture, DynamicTextureId, DynamicTexturePlatform, Pixels, Size,
    Window, set_dynamic_texture_platform,
};
use parking_lot::Mutex;

use crate::WgpuContext;

#[derive(Clone, Default)]
pub(crate) struct TextureStore(Arc<Mutex<HashMap<DynamicTextureId, wgpu::TextureView>>>);

impl TextureStore {
    pub(crate) fn view(&self, id: DynamicTextureId) -> Option<wgpu::TextureView> {
        self.0.lock().get(&id).cloned()
    }
}

/// LIMUSIC: textures the app fills from the CPU (the frames of a music video), as the DirectX and
/// Metal renderers have.
struct Uploads {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    format: wgpu::TextureFormat,
    textures: HashMap<DynamicTextureId, (wgpu::Texture, wgpu::TextureView)>,
}

struct UploadPlatform(Mutex<Uploads>);

static UPLOADS: OnceLock<Arc<UploadPlatform>> = OnceLock::new();

/// LIMUSIC: uploads go to the device a window draws with. Called for each window's renderer, not
/// for each context: a context can be made and turned down (software Vulkan, before GL is tried),
/// and a lost device is replaced. Textures of another device go, and the app's next upload into one
/// is refused, so it makes a new one.
pub(crate) fn upload_to(context: &WgpuContext) {
    let uploads = Uploads {
        device: Arc::clone(&context.device),
        queue: Arc::clone(&context.queue),
        format: context.color_texture_format(),
        textures: HashMap::new(),
    };
    if let Some(platform) = UPLOADS.get() {
        let mut now = platform.0.lock();
        if !Arc::ptr_eq(&now.device, &uploads.device) {
            *now = uploads;
        }
        return;
    }
    let platform = Arc::new(UploadPlatform(Mutex::new(uploads)));
    if UPLOADS.set(platform.clone()).is_ok() {
        set_dynamic_texture_platform(platform);
    }
}

/// LIMUSIC: what a sprite of an uploaded texture samples. `None` on another device: after a loss
/// the windows get their new one in turn, and wgpu panics on a texture of the other. Compared by
/// address: wgpu's `==` takes the first devices of two instances for the same one.
pub(crate) fn uploaded_view(
    id: DynamicTextureId,
    device: &wgpu::Device,
) -> Option<wgpu::TextureView> {
    let uploads = UPLOADS.get()?.0.lock();
    if !std::ptr::eq(&*uploads.device, device) {
        return None;
    }
    uploads.textures.get(&id).map(|(_, view)| view.clone())
}

impl Uploads {
    fn write(&self, texture: &wgpu::Texture, bounds: Bounds<DevicePixels>, bytes: &[u8]) {
        let mut data = Cow::Borrowed(bytes);
        if self.format == wgpu::TextureFormat::Rgba8Unorm {
            for pixel in data.to_mut().chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: bounds.origin.x.0 as u32,
                    y: bounds.origin.y.0 as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bounds.size.width.0 as u32 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: bounds.size.width.0 as u32,
                height: bounds.size.height.0 as u32,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl DynamicTexturePlatform for UploadPlatform {
    fn create_texture(
        &self,
        id: DynamicTextureId,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<()> {
        let mut uploads = self.0.lock();
        let limit = uploads.device.limits().max_texture_dimension_2d;
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        anyhow::ensure!(
            width <= limit && height <= limit,
            "dynamic texture size must be within the device's {limit} pixel limit"
        );
        let texture = uploads.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dynamic_upload_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: uploads.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let all = Bounds {
            origin: Default::default(),
            size,
        };
        uploads.write(&texture, all, bytes);
        let view = texture.create_view(&Default::default());
        uploads.textures.insert(id, (texture, view));
        Ok(())
    }

    fn update_texture(
        &self,
        id: DynamicTextureId,
        bounds: Bounds<DevicePixels>,
        bytes: &[u8],
    ) -> Result<()> {
        let uploads = self.0.lock();
        let (texture, _) = uploads.textures.get(&id).context("unknown dynamic texture")?;
        uploads.write(texture, bounds, bytes);
        Ok(())
    }

    fn remove_texture(&self, id: DynamicTextureId) {
        self.0.lock().textures.remove(&id);
    }
}

/// An owned render target that GPUI samples without an upload or transfer copy.
///
/// Allocate it from the context drawing the window. Dropping it frees its
/// entry and retires its sprite id, so later sprite lookups skip it.
/// Notify the view when removing content, as for other view state changes.
/// A different context cannot resolve its id, even on the same adapter.
///
/// Check the creating context's `device_lost()` when handling device loss,
/// even if contents change rarely. Drop its targets promptly, before replacing
/// the context: each owner retains a context clone and its device. Recreate
/// targets from the replacement context and render their contents again.
/// `render` refuses a lost device; `paint` can still succeed for a stale owner,
/// but the replacement context skips its sprite and displays no texture.
pub struct WgpuDynamicTexture {
    context: WgpuContext,
    texture: DynamicTexture,
}

impl WgpuContext {
    /// Allocates a GPU-written dynamic texture on this context's device.
    ///
    /// The view uses `color_texture_format()` and `RENDER_ATTACHMENT |
    /// TEXTURE_BINDING`. There is no initial pixel upload. Render new contents
    /// with `WgpuDynamicTexture::render`, then paint with its `paint` method.
    pub fn create_dynamic_texture(&self, size: Size<DevicePixels>) -> Result<WgpuDynamicTexture> {
        anyhow::ensure!(!self.device_lost(), "dynamic texture device is lost");
        let limit = self.device.limits().max_texture_dimension_2d;
        anyhow::ensure!(
            size.width.0 > 0
                && size.height.0 > 0
                && size.width.0 as u32 <= limit
                && size.height.0 as u32 <= limit,
            "dynamic texture size must be positive and within the device's {limit} pixel limit"
        );
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dynamic_texture"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.color_texture_format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let texture = DynamicTexture::new_gpu(size)?;
        self.fast_dynamic_textures
            .0
            .lock()
            .insert(texture.id(), target.create_view(&Default::default()));
        Ok(WgpuDynamicTexture {
            context: self.clone(),
            texture,
        })
    }
}

impl WgpuDynamicTexture {
    /// Writes new contents and refreshes the window only after success.
    ///
    /// Submit the producer's commands on the creating context's queue before
    /// returning. GPUI's later submission samples the same texture; queue
    /// ordering makes a CPU wait or transfer copy unnecessary. Do not submit
    /// partial writes and then return an error. Call only when contents change.
    /// Outside paint, success requests a redraw. During paint it updates the
    /// current frame without scheduling another frame.
    /// Only this window is refreshed; notify other windows displaying the
    /// target so they redraw its new contents too.
    pub fn render<T>(
        &self,
        window: &mut Window,
        render: impl FnOnce(&wgpu::TextureView) -> Result<T>,
    ) -> Result<T> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "dynamic texture device is lost"
        );
        let view = self
            .context
            .fast_dynamic_textures
            .view(self.texture.id())
            .ok_or_else(|| anyhow::anyhow!("dynamic texture was removed"))?;
        let result = render(&view)?;
        window.refresh_dynamic_texture(self.texture)?;
        Ok(result)
    }

    /// Paints with the window's current clipping, opacity and painter order.
    /// Call during paint in a window using the creating context.
    pub fn paint(&self, window: &mut Window, bounds: Bounds<Pixels>) -> Result<()> {
        window.paint_dynamic_texture(bounds, self.texture)
    }
}

impl Drop for WgpuDynamicTexture {
    fn drop(&mut self) {
        self.context
            .fast_dynamic_textures
            .0
            .lock()
            .remove(&self.texture.id());
        self.texture.remove();
    }
}

#[cfg(all(test, feature = "test-support", not(target_family = "wasm")))]
mod tests;
