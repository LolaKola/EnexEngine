//! Дескрипторы с поддержкой bindless (descriptor indexing).
//! Layout создаётся с флагом UPDATE_AFTER_BIND — можно обновлять дескрипторы без пересоздания pipeline.

use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::Result;

/// Схема ресурсов: какой binding, какого типа, в каком шейдере виден
pub struct DescriptorLayout {
    pub handle: vk::DescriptorSetLayout,
}

impl DescriptorLayout {
    pub fn new(ctx: &VkContext, bindings: &[vk::DescriptorSetLayoutBinding<'_>]) -> Result<Self> {
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
        let handle =
            unsafe { ctx.device.create_descriptor_set_layout(&info, None) }.map_err(vk_err)?;
        Ok(Self { handle })
    }

    pub fn destroy(&self, ctx: &VkContext) {
        unsafe { ctx.device.destroy_descriptor_set_layout(self.handle, None) };
    }
}

/// Пул с флагом UPDATE_AFTER_BIND — позволяет обновлять дескрипторы во время рендера
pub struct DescriptorPool {
    handle: vk::DescriptorPool,
}

impl DescriptorPool {
    pub fn new(ctx: &VkContext, max_sets: u32, sizes: &[vk::DescriptorPoolSize]) -> Result<Self> {
        let info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(max_sets)
            .pool_sizes(sizes);
        let handle = unsafe { ctx.device.create_descriptor_pool(&info, None) }.map_err(vk_err)?;
        Ok(Self { handle })
    }

    pub fn allocate(
        &self,
        ctx: &VkContext,
        layouts: &[vk::DescriptorSetLayout],
    ) -> Result<Vec<vk::DescriptorSet>> {
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.handle)
            .set_layouts(layouts);
        unsafe { ctx.device.allocate_descriptor_sets(&info) }.map_err(vk_err)
    }

    pub fn destroy(&self, ctx: &VkContext) {
        unsafe { ctx.device.destroy_descriptor_pool(self.handle, None) };
    }
}

/// Привязать uniform-буфер к конкретному binding в наборе
pub fn write_uniform_buffer(
    ctx: &VkContext,
    set: vk::DescriptorSet,
    binding: u32,
    buffer: vk::Buffer,
    size: u64,
) {
    let buffer_info = vk::DescriptorBufferInfo::default()
        .buffer(buffer)
        .offset(0)
        .range(size);
    let write = vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .dst_array_element(0)
        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
        .buffer_info(std::slice::from_ref(&buffer_info));
    unsafe {
        ctx.device
            .update_descriptor_sets(std::slice::from_ref(&write), &[])
    };
}

/// Привязать массив текстур + sampler к binding (bindless)
pub fn write_texture_array(
    ctx: &VkContext,
    set: vk::DescriptorSet,
    binding: u32,
    views: &[vk::ImageView],
    samplers: &[vk::Sampler],
) {
    let image_infos: Vec<vk::DescriptorImageInfo> = views
        .iter()
        .zip(samplers.iter())
        .map(|(&view, &sampler)| {
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .sampler(sampler)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        })
        .collect();
    let write = vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .dst_array_element(0)
        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
        .image_info(&image_infos);
    unsafe {
        ctx.device
            .update_descriptor_sets(std::slice::from_ref(&write), &[])
    };
}
