//! enex_rhi_vk — реализация RHI на Vulkan через ash.
//! ВСЕ вызовы ash живут только здесь.

mod buffer;
mod depth;
mod descriptors;
mod graph_executor;
mod instance;
mod pipeline;
mod swapchain;
mod texture;
mod util;

pub use buffer::{Buffer, create_allocator, create_buffer, upload_buffer};
pub use depth::DepthBuffer;
pub use descriptors::{
    DescriptorLayout, DescriptorPool, write_texture_array, write_uniform_buffer,
};
pub use gpu_allocator::MemoryLocation;
pub use gpu_allocator::vulkan::Allocator;
pub use graph_executor::{GraphExecutionContext, ResourceView};
pub use instance::VkContext;
pub use pipeline::{GraphicsPipeline, GraphicsPipelineDesc};
pub use swapchain::{FRAMES_IN_FLIGHT, Swapchain};
pub use texture::Texture;

use enex_core::error::Result;
use enex_rhi::Backend;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// Наш Vulkan-бэкенд
pub struct VkBackend;

impl Backend for VkBackend {
    type Context = VkContext;

    fn create_context(
        window: &dyn HasWindowHandle,
        display: &dyn HasDisplayHandle,
        app_name: &str,
        validation: bool,
    ) -> Result<VkContext> {
        VkContext::new(window, display, app_name, validation)
    }
}

// Удобный реэкспорт, чтобы снаружи писать enex_rhi_vk::RenderContext
pub use enex_rhi::{DeviceCaps, RenderContext};
