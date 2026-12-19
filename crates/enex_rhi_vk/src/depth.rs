//! Буфер глубины (Z-buffer). Без него дальние грани рисуются поверх ближних.

use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::Result;
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator};

pub struct DepthBuffer {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    allocation: Option<Allocation>,
}

impl DepthBuffer {
    /// D32_SFLOAT — 32 бита точности, поддерживается везде, где есть Vulkan
    pub fn new(
        ctx: &VkContext,
        allocator: &mut Allocator,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let format = vk::Format::D32_SFLOAT;

        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            // OPTIMAL tiling: глубина читается GPU-оптимальным способом
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let image = unsafe { ctx.device.create_image(&info, None) }.map_err(vk_err)?;

        let req = unsafe { ctx.device.get_image_memory_requirements(image) };
        let allocation = allocator
            .allocate(&AllocationCreateDesc {
                name: "depth buffer",
                requirements: req,
                location: MemoryLocation::GpuOnly,
                linear: false, // текстуры/depth — tiled, не linear
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(|e| enex_core::error::EnexError::Render(format!("Память depth: {e}")))?;
        unsafe {
            ctx.device
                .bind_image_memory(image, allocation.memory(), allocation.offset())
        }
        .map_err(vk_err)?;

        // View с аспектом DEPTH (не COLOR!)
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::DEPTH,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        let view = unsafe { ctx.device.create_image_view(&view_info, None) }.map_err(vk_err)?;

        Ok(Self {
            image,
            view,
            format,
            allocation: Some(allocation),
        })
    }

    pub fn destroy(&mut self, ctx: &VkContext, allocator: &mut Allocator) {
        unsafe {
            ctx.device.destroy_image_view(self.view, None);
            ctx.device.destroy_image(self.image, None);
        }
        if let Some(alloc) = self.allocation.take() {
            let _ = allocator.free(alloc);
        }
    }
}
