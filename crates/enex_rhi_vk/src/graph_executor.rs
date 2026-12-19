//! Исполнение RenderGraph на Vulkan: маппинг абстрактных Access в реальные
//! VkImageLayout / pipeline_stage / access_mask и вставка барьеров.

use crate::instance::VkContext;
use ash::vk;
use enex_core::error::Result;
use enex_render::{Access, GraphPlan, PassId};

/// Как Vulkan-бэкенд видит ресурс графа: VkImage + текущий layout
pub struct ResourceView {
    pub image: vk::Image,
    pub aspect: vk::ImageAspectFlags,
    pub current_layout: vk::ImageLayout,
}

/// Контекст исполнения: мапа ресурсов + текущие layout'ы
pub struct GraphExecutionContext<'a> {
    pub ctx: &'a VkContext,
    pub cmd: vk::CommandBuffer,
    /// По ResourceId — текущее состояние ресурса (image + layout)
    pub resources: Vec<ResourceView>,
}

impl<'a> GraphExecutionContext<'a> {
    pub fn new(ctx: &'a VkContext, cmd: vk::CommandBuffer, resources: Vec<ResourceView>) -> Self {
        Self {
            ctx,
            cmd,
            resources,
        }
    }

    /// Применить все транзишены из плана перед указанным проходом.
    /// Вызывать в начале каждого прохода.
    pub fn apply_transitions_for(&mut self, plan: &GraphPlan, before_pass: PassId) -> Result<()> {
        let mut barriers = Vec::new();
        // Объединяем dst_stage всех транзишенов — это второй аргумент cmd_pipeline_barrier
        let mut dst_stages = vk::PipelineStageFlags::empty();

        for t in &plan.transitions {
            if t.before_pass != before_pass {
                continue;
            }
            let res = &mut self.resources[t.resource as usize];
            let (new_layout, dst_stage, dst_access) = access_to_vulkan(t.to);

            // Накапливаем stage'и для барьера
            dst_stages |= dst_stage;

            barriers.push(
                vk::ImageMemoryBarrier::default()
                    .old_layout(res.current_layout)
                    .new_layout(new_layout)
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(dst_access)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(res.image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: res.aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    }),
            );
            res.current_layout = new_layout;
        }

        if !barriers.is_empty() {
            unsafe {
                self.ctx.device.cmd_pipeline_barrier(
                    self.cmd,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    dst_stages,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &barriers,
                );
            }
        }
        Ok(())
    }
}

/// Маппинг абстрактного Access → (VkImageLayout, pipeline_stage, access_mask)
fn access_to_vulkan(a: Access) -> (vk::ImageLayout, vk::PipelineStageFlags, vk::AccessFlags) {
    use vk::{AccessFlags as A, ImageLayout as L, PipelineStageFlags as S};
    match a {
        Access::ShaderRead => (
            L::SHADER_READ_ONLY_OPTIMAL,
            S::FRAGMENT_SHADER,
            A::SHADER_READ,
        ),
        Access::ColorAttachmentWrite => (
            L::COLOR_ATTACHMENT_OPTIMAL,
            S::COLOR_ATTACHMENT_OUTPUT,
            A::COLOR_ATTACHMENT_WRITE,
        ),
        Access::DepthAttachmentWrite => (
            L::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS,
            A::DEPTH_STENCIL_ATTACHMENT_WRITE,
        ),
        Access::DepthAttachmentRead => (
            L::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
            S::FRAGMENT_SHADER,
            A::DEPTH_STENCIL_ATTACHMENT_READ,
        ),
        Access::TransferRead => (L::TRANSFER_SRC_OPTIMAL, S::TRANSFER, A::TRANSFER_READ),
        Access::TransferWrite => (L::TRANSFER_DST_OPTIMAL, S::TRANSFER, A::TRANSFER_WRITE),
        Access::Present => (L::PRESENT_SRC_KHR, S::BOTTOM_OF_PIPE, A::empty()),
    }
}
