//! Graphics pipeline — "состояние GPU" для отрисовки.
//! Пока минимальный: без дескрипторов и vertex-буферов.
//! Описание пайплайна переедет в enex_rhi на Фазе 3 (render graph).

use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::{EnexError, Result};

/// Что нужно знать, чтобы собрать пайплайн
pub struct GraphicsPipelineDesc<'a> {
    pub vert_spv: &'a [u8],
    pub frag_spv: &'a [u8],
    pub color_format: vk::Format, // формат картинки, в которую рисуем

    /// Как расположены вершины в буфере (шаг, binding)
    pub vertex_bindings: &'a [vk::VertexInputBindingDescription],
    /// Где внутри вершины лежат поля (location, формат, смещение)
    pub vertex_attributes: &'a [vk::VertexInputAttributeDescription],
    /// Схемы ресурсов, которые видит шейдер (set 0, set 1, ...)
    pub set_layouts: &'a [vk::DescriptorSetLayout],

    /// Формат буфера глубины, если он есть
    pub depth_format: Option<vk::Format>,
    /// Включён ли тест и запись глубины
    pub depth_test: bool,
}

pub struct GraphicsPipeline {
    pub pipeline: vk::Pipeline,
    pub layout: vk::PipelineLayout,
}

impl GraphicsPipeline {
    pub fn new(ctx: &VkContext, desc: &GraphicsPipelineDesc<'_>) -> Result<Self> {
        // --- 1. Загружаем SPIR-V как шейдерные модули ---
        let vert_code = spv_words(desc.vert_spv)?;
        let frag_code = spv_words(desc.frag_spv)?;
        let vert_info = vk::ShaderModuleCreateInfo::default().code(&vert_code);
        let frag_info = vk::ShaderModuleCreateInfo::default().code(&frag_code);
        let vert = unsafe { ctx.device.create_shader_module(&vert_info, None) }.map_err(vk_err)?;
        let frag = unsafe { ctx.device.create_shader_module(&frag_info, None) }.map_err(vk_err)?;

        let entry = c"main"; // точка входа в шейдере
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vert)
                .name(entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(frag)
                .name(entry),
        ];

        // --- 2. Описание вершинного входа: как читать данные из буфера ---
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(desc.vertex_bindings)
            .vertex_attribute_descriptions(desc.vertex_attributes);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST)
            .primitive_restart_enable(false);

        // --- 3. Viewport и scissor задаём динамически в кадре ---
        // Благодаря этому resize НЕ требует пересоздания пайплайна
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        // --- 4. Растеризация: заливка, без отсечения задних граней (пока) ---
        let rasterizer = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);

        // Глубина: рисуем только то, что ближе (LESS), пишем глубину
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(desc.depth_test)
            .depth_write_enable(desc.depth_test)
            .depth_compare_op(vk::CompareOp::LESS)
            .depth_bounds_test_enable(false)
            .stencil_test_enable(false);

        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);

        // --- 5. Блендинг выключен: пишем цвет как есть ---
        let blend_attachment = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(false);
        let blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(std::slice::from_ref(&blend_attachment));

        // --- 6. Layout: какие наборы ресурсов доступны шейдерам ---
        // MVP передаётся на каждую модель через vertex-stage push constants.
        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(64);
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(desc.set_layouts)
            .push_constant_ranges(std::slice::from_ref(&push_range));
        let layout =
            unsafe { ctx.device.create_pipeline_layout(&layout_info, None) }.map_err(vk_err)?;

        // --- 7. Вместо renderpass указываем формат цели напрямую ---
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(std::slice::from_ref(&desc.color_format))
            .depth_attachment_format(desc.depth_format.unwrap_or(vk::Format::UNDEFINED));

        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&rasterizer)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout)
            .push_next(&mut rendering);

        let pipelines = unsafe {
            ctx.device.create_graphics_pipelines(
                vk::PipelineCache::null(),
                std::slice::from_ref(&info),
                None,
            )
        }
        .map_err(|(_, e)| vk_err(e))?;

        // Модули больше не нужны: код уже внутри пайплайна
        unsafe {
            ctx.device.destroy_shader_module(vert, None);
            ctx.device.destroy_shader_module(frag, None);
        }

        enex_core::info!("Graphics pipeline создан");
        Ok(Self {
            pipeline: pipelines[0],
            layout,
        })
    }

    /// Явное освобождение — как у Swapchain, до уничтожения VkContext
    pub fn destroy(&self, ctx: &VkContext) {
        unsafe {
            // Ждём GPU: пайплайн мог использоваться в последнем отправленном кадре
            let _ = ctx.device.device_wait_idle();
            ctx.device.destroy_pipeline(self.pipeline, None);
            ctx.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

/// SPIR-V — это поток u32. Конвертируем байты в слова с проверкой размера.
/// Vec<u32> гарантирует нужное выравнивание, чего &[u8] не даёт.
fn spv_words(spv: &[u8]) -> Result<Vec<u32>> {
    if spv.is_empty() || !spv.len().is_multiple_of(4) {
        return Err(EnexError::Render("Битый SPIR-V: длина не кратна 4".into()));
    }
    // Разбиваем SPIR-V на слова u32 без промежуточного копирования.
    let (words, remainder) = spv.as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(EnexError::Render("Битый SPIR-V: остаток после разбиения".into()));
    }
    Ok(words.iter().map(|word| u32::from_le_bytes(*word)).collect())
}
