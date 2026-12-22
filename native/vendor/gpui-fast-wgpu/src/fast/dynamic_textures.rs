// Modified by Longbridge for gpui-fast.
//! GPU-written textures sampled directly by the ordinary sprite pipeline.
//!
//! The context owns the lookup table; the producer owns each entry through
//! `WgpuDynamicTexture`. No GPU objects enter GPUI's process-wide upload
//! backend, so browser handles stay on their browser thread too.

use std::{borrow::Cow, collections::HashMap, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::{
    Bounds, DevicePixels, DynamicTexture, DynamicTextureId, DynamicTexturePlatform, Pixels, Size,
    Window, set_dynamic_texture_platform,
};
use parking_lot::{Mutex, RwLock};

use crate::WgpuContext;

#[derive(Clone, Default)]
pub(crate) struct TextureStore(Arc<Mutex<HashMap<DynamicTextureId, wgpu::TextureView>>>);

impl TextureStore {
    pub(crate) fn view(&self, id: DynamicTextureId) -> Option<wgpu::TextureView> {
        self.0.lock().get(&id).cloned()
    }
}

struct UploadEntry {
    size: Size<DevicePixels>,
    gpu: Option<(wgpu::Texture, wgpu::TextureView)>,
}

struct WgpuDynamicTexturePlatform {
    gpu: RwLock<(Arc<wgpu::Device>, Arc<wgpu::Queue>, wgpu::TextureFormat)>,
    textures: Mutex<HashMap<DynamicTextureId, UploadEntry>>,
}

static UPLOAD_PLATFORM: RwLock<Option<Arc<WgpuDynamicTexturePlatform>>> = RwLock::new(None);

/// LIMUSIC: installs the CPU-upload dynamic texture backend for wgpu.
pub(crate) fn init_upload_platform(
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    format: wgpu::TextureFormat,
) {
    let mut platform = UPLOAD_PLATFORM.write();
    if platform.is_none() {
        let backend = Arc::new(WgpuDynamicTexturePlatform {
            gpu: RwLock::new((Arc::clone(device), Arc::clone(queue), format)),
            textures: Mutex::new(HashMap::new()),
        });
        set_dynamic_texture_platform(backend.clone());
        *platform = Some(backend);
    }
}

/// LIMUSIC: updates the upload backend after a device-lost recovery so textures
/// recreate lazily on the next upload.
pub(crate) fn handle_device_lost(context: &WgpuContext) {
    let Some(platform) = UPLOAD_PLATFORM.read().clone() else {
        return;
    };
    *platform.gpu.write() = (
        Arc::clone(&context.device),
        Arc::clone(&context.queue),
        context.color_texture_format(),
    );
    for entry in platform.textures.lock().values_mut() {
        entry.gpu = None;
    }
}

/// LIMUSIC: resolves a CPU-uploaded dynamic texture view for sprite rendering.
pub(crate) fn uploaded_view(id: DynamicTextureId) -> Option<wgpu::TextureView> {
    let platform = UPLOAD_PLATFORM.read();
    let platform = platform.as_ref()?;
    let textures = platform.textures.lock();
    let (_, view) = textures.get(&id)?.gpu.as_ref()?;
    Some(view.clone())
}

fn create_upload_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: Size<DevicePixels>,
) -> Result<(wgpu::Texture, wgpu::TextureView)> {
    let limit = device.limits().max_texture_dimension_2d;
    anyhow::ensure!(
        size.width.0 > 0
            && size.height.0 > 0
            && size.width.0 as u32 <= limit
            && size.height.0 as u32 <= limit,
        "dynamic texture size must be positive and within the device's {limit} pixel limit"
    );
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("dynamic_upload_texture"),
        size: wgpu::Extent3d {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok((texture, view))
}

fn upload_region(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    format: wgpu::TextureFormat,
    bounds: Bounds<DevicePixels>,
    bytes: &[u8],
) {
    let data: Cow<'_, [u8]> = match format {
        wgpu::TextureFormat::Rgba8Unorm => {
            let mut swapped = bytes.to_vec();
            for pixel in swapped.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            Cow::Owned(swapped)
        }
        _ => Cow::Borrowed(bytes),
    };
    queue.write_texture(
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

impl DynamicTexturePlatform for WgpuDynamicTexturePlatform {
    fn create_texture(
        &self,
        id: DynamicTextureId,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<()> {
        let (device, queue, format) = self.gpu.read().clone();
        let (texture, view) = create_upload_texture(&device, format, size)?;
        let bounds = Bounds {
            origin: gpui::point(DevicePixels(0), DevicePixels(0)),
            size,
        };
        upload_region(&queue, &texture, format, bounds, bytes);
        self.textures.lock().insert(
            id,
            UploadEntry {
                size,
                gpu: Some((texture, view)),
            },
        );
        Ok(())
    }

    fn update_texture(
        &self,
        id: DynamicTextureId,
        bounds: Bounds<DevicePixels>,
        bytes: &[u8],
    ) -> Result<()> {
        let (device, queue, format) = self.gpu.read().clone();
        let mut textures = self.textures.lock();
        let entry = textures.get_mut(&id).context("unknown dynamic texture")?;
        if entry.gpu.is_none() {
            entry.gpu = Some(create_upload_texture(&device, format, entry.size)?);
        }
        let (texture, _) = entry.gpu.as_ref().expect("texture created above");
        upload_region(&queue, texture, format, bounds, bytes);
        Ok(())
    }

    fn remove_texture(&self, id: DynamicTextureId) {
        self.textures.lock().remove(&id);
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
