//! Текстуры: VkImage + view + sampler + генерация мипмапов через blit.

use crate::buffer::create_buffer;
use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::{EnexError, Result};
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator};

pub struct Texture {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub sampler: vk::Sampler,
    pub mip_levels: u32,
    allocation: Option<Allocation>,
}

impl Texture {
    /// pixels — RGBA8, длина = width*height*4
    pub fn new(
        ctx: &VkContext,
        allocator: &mut Allocator,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Self> {
        // Число мипов: пока размер не станет 1x1
        let mip_levels = (width.max(height) as f32).log2().floor() as u32 + 1;
        let format = vk::Format::R8G8B8A8_SRGB;

        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(mip_levels)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            // TRANSFER_DST — загрузка, TRANSFER_SRC — blit для мипов, SAMPLED — чтение шейдером
            .usage(
                vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::SAMPLED,
            )
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let image = unsafe { ctx.device.create_image(&info, None) }.map_err(vk_err)?;

        let req = unsafe { ctx.device.get_image_memory_requirements(image) };
        let allocation = allocator
            .allocate(&AllocationCreateDesc {
                name: "texture",
                requirements: req,
                location: MemoryLocation::GpuOnly,
                linear: false,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(|e| EnexError::Render(format!("Память текстуры: {e}")))?;
        unsafe {
            ctx.device
                .bind_image_memory(image, allocation.memory(), allocation.offset())
        }
        .map_err(vk_err)?;

        // Пиксели → staging → mip 0
        let mut staging = create_buffer(
            ctx,
            allocator,
            "tex staging",
            pixels.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            MemoryLocation::CpuToGpu,
        )?;
        staging.write(pixels)?;

        ctx.one_time_submit(|cmd| unsafe {
            // mip 0 готов принять копирование
            mip_barrier(
                ctx,
                cmd,
                image,
                MipBarrierDesc {
                    mip: 0,
                    old_layout: vk::ImageLayout::UNDEFINED,
                    new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    src_access: vk::AccessFlags::empty(),
                    dst_access: vk::AccessFlags::TRANSFER_WRITE,
                    src_stage: vk::PipelineStageFlags::TOP_OF_PIPE,
                    dst_stage: vk::PipelineStageFlags::TRANSFER,
                },
            );

            let copy = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
            };
            ctx.device.cmd_copy_buffer_to_image(
                cmd,
                staging.handle,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy],
            );

            // Остальные мипы: blit из предыдущего с линейной фильтрацией
            for mip in 1..mip_levels {
                let prev_w = (width >> (mip - 1)).max(1);
                let prev_h = (height >> (mip - 1)).max(1);
                let cur_w = (width >> mip).max(1);
                let cur_h = (height >> mip).max(1);

                // предыдущий становится источником, текущий — целью
                mip_barrier(
                    ctx,
                    cmd,
                    image,
                    MipBarrierDesc {
                        mip: mip - 1,
                        old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        src_access: vk::AccessFlags::TRANSFER_WRITE,
                        dst_access: vk::AccessFlags::TRANSFER_READ,
                        src_stage: vk::PipelineStageFlags::TRANSFER,
                        dst_stage: vk::PipelineStageFlags::TRANSFER,
                    },
                );
                mip_barrier(
                    ctx,
                    cmd,
                    image,
                    MipBarrierDesc {
                        mip: mip,
                        old_layout: vk::ImageLayout::UNDEFINED,
                        new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        src_access: vk::AccessFlags::empty(),
                        dst_access: vk::AccessFlags::TRANSFER_WRITE,
                        src_stage: vk::PipelineStageFlags::TOP_OF_PIPE,
                        dst_stage: vk::PipelineStageFlags::TRANSFER,
                    },
                );

                let blit = vk::ImageBlit {
                    src_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: mip - 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    src_offsets: [
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: prev_w as i32,
                            y: prev_h as i32,
                            z: 1,
                        },
                    ],
                    dst_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: mip,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    dst_offsets: [
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: cur_w as i32,
                            y: cur_h as i32,
                            z: 1,
                        },
                    ],
                };
                ctx.device.cmd_blit_image(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[blit],
                    vk::Filter::LINEAR,
                );

                // предыдущий mip больше не пишется — отдаём шейдеру
                mip_barrier(
                    ctx,
                    cmd,
                    image,
                    MipBarrierDesc {
                        mip: mip - 1,
                        old_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                        src_access: vk::AccessFlags::TRANSFER_READ,
                        dst_access: vk::AccessFlags::SHADER_READ,
                        src_stage: vk::PipelineStageFlags::TRANSFER,
                        dst_stage: vk::PipelineStageFlags::FRAGMENT_SHADER,
                    },
                );
            }

            // последний mip тоже в SHADER_READ_ONLY
            mip_barrier(
                ctx,
                cmd,
                image,
                MipBarrierDesc {
                    mip: mip_levels - 1,
                    old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    src_access: vk::AccessFlags::TRANSFER_WRITE,
                    dst_access: vk::AccessFlags::SHADER_READ,
                    src_stage: vk::PipelineStageFlags::TRANSFER,
                    dst_stage: vk::PipelineStageFlags::FRAGMENT_SHADER,
                },
            );
        })?;
        staging.destroy(ctx, allocator);

        // View на все мипы
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: mip_levels,
                base_array_layer: 0,
                layer_count: 1,
            });
        let view = unsafe { ctx.device.create_image_view(&view_info, None) }.map_err(vk_err)?;

        // Sampler: трилинейная фильтрация + анизотропия 8x
        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::REPEAT)
            .address_mode_w(vk::SamplerAddressMode::REPEAT)
            .anisotropy_enable(true)
            .max_anisotropy(8.0)
            .compare_enable(false)
            .min_lod(0.0)
            .max_lod(mip_levels as f32)
            .mip_lod_bias(0.0);
        let sampler = unsafe { ctx.device.create_sampler(&sampler_info, None) }.map_err(vk_err)?;

        enex_core::info!("Текстура: {}x{} | мипов: {}", width, height, mip_levels);
        Ok(Self {
            image,
            view,
            sampler,
            mip_levels,
            allocation: Some(allocation),
        })
    }

    pub fn destroy(&mut self, ctx: &VkContext, allocator: &mut Allocator) {
        unsafe {
            ctx.device.destroy_sampler(self.sampler, None);
            ctx.device.destroy_image_view(self.view, None);
            ctx.device.destroy_image(self.image, None);
        }
        if let Some(alloc) = self.allocation.take() {
            let _ = allocator.free(alloc);
        }
    }
}

/// Описание перехода одного mip-уровня между состояниями Vulkan.
struct MipBarrierDesc {
    mip: u32,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
    src_access: vk::AccessFlags,
    dst_access: vk::AccessFlags,
    src_stage: vk::PipelineStageFlags,
    dst_stage: vk::PipelineStageFlags,
}

/// Барьер для одного mip-уровня.
fn mip_barrier(
    ctx: &VkContext,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    desc: MipBarrierDesc,
) {
    let barrier = vk::ImageMemoryBarrier::default()
        .old_layout(desc.old_layout)
        .new_layout(desc.new_layout)
        .src_access_mask(desc.src_access)
        .dst_access_mask(desc.dst_access)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: desc.mip,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        });
    unsafe {
        ctx.device.cmd_pipeline_barrier(
            cmd,
            desc.src_stage,
            desc.dst_stage,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier],
        );
    }
}
