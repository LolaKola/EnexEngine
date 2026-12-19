//! Swapchain — цепочка картинок, которые по очереди показываются в окне.
//! Здесь же: command pool, буферы команд и синхронизация кадров.
//!
//! Схема кадра:
//!   wait(fence) -> acquire image -> reset cmd -> записать команды ->
//!   submit(signal render_finished) -> present(wait render_finished)
//!
//! Важно: бинарные семафоры нельзя переиспользовать, пока их ждёт present.
//! Поэтому acquire- и render_finished-семафоры идут по числу картинок swapchain,
//! а fence — по числу кадров в полёте (FRAMES_IN_FLIGHT).

use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::Result;

/// Сколько кадров CPU может готовить одновременно, не дожидаясь GPU
pub const FRAMES_IN_FLIGHT: usize = 2;

pub struct Swapchain {
    pub handle: vk::SwapchainKHR,
    pub images: Vec<vk::Image>,
    pub views: Vec<vk::ImageView>,
    pub format: vk::Format,
    pub extent: vk::Extent2D,

    command_pool: vk::CommandPool,
    command_buffers: Vec<vk::CommandBuffer>,

    // Синхронизация
    image_available: Vec<vk::Semaphore>, // по числу картинок
    render_finished: Vec<vk::Semaphore>, // по числу картинок (их ждёт present)
    in_flight: Vec<vk::Fence>,           // по числу кадров в полёте

    current_frame: usize,
    /// Индекс картинки, полученной в этом кадре (для записи команд)
    pub image_index: u32,
    /// Нужно ли пересоздать swapchain (resize / потеря окна)
    pub needs_recreate: bool,
}

impl Swapchain {
    pub fn new(ctx: &VkContext, width: u32, height: u32) -> Result<Self> {
        let (handle, images, format, extent) =
            create_chain(ctx, width, height, vk::SwapchainKHR::null())?;
        let views = create_views(ctx, &images, format)?;

        // --- Command pool: пул, из которого выделяем буферы команд ---
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(ctx.queue_family)
            // RESET_COMMAND_BUFFER позволяет перезаписывать каждый буфер отдельно
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool =
            unsafe { ctx.device.create_command_pool(&pool_info, None) }.map_err(vk_err)?;

        // По одному буферу команд на кадр в полёте
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(FRAMES_IN_FLIGHT as u32);
        let command_buffers =
            unsafe { ctx.device.allocate_command_buffers(&alloc_info) }.map_err(vk_err)?;

        // --- Семафоры и fence ---
        let sem_info = vk::SemaphoreCreateInfo::default();
        let fence_info = vk::FenceCreateInfo::default()
            // SIGNALED: первый wait должен сразу пройти, иначе deadlock на 1-м кадре
            .flags(vk::FenceCreateFlags::SIGNALED);

        let mut image_available = Vec::new();
        for _ in 0..images.len() {
            image_available
                .push(unsafe { ctx.device.create_semaphore(&sem_info, None) }.map_err(vk_err)?);
        }

        // render_finished: по картинкам — безопасно переиспользовать после acquire
        let mut render_finished = Vec::new();
        for _ in 0..images.len() {
            render_finished
                .push(unsafe { ctx.device.create_semaphore(&sem_info, None) }.map_err(vk_err)?);
        }
        // fence: по кадрам в полёте — ограничивает, сколько кадров CPU готовит заранее
        let mut in_flight = Vec::new();
        for _ in 0..FRAMES_IN_FLIGHT {
            in_flight.push(unsafe { ctx.device.create_fence(&fence_info, None) }.map_err(vk_err)?);
        }

        enex_core::info!(
            "Swapchain: {}x{} | картинок: {} | кадров в полёте: {}",
            extent.width,
            extent.height,
            images.len(),
            FRAMES_IN_FLIGHT
        );

        Ok(Self {
            handle,
            images,
            views,
            format,
            extent,
            command_pool,
            command_buffers,
            image_available,
            render_finished,
            in_flight,
            current_frame: 0,
            image_index: 0,
            needs_recreate: false,
        })
    }

    /// Начало кадра. Возвращает Ok(false), если кадр пропущен (окно свёрнуто/устарело).
    pub fn begin_frame(&mut self, ctx: &VkContext) -> Result<bool> {
        let fence = self.in_flight[self.current_frame];

        // Ждём, пока GPU освободит ресурсы этого слота кадра
        unsafe { ctx.device.wait_for_fences(&[fence], true, u64::MAX) }.map_err(vk_err)?;

        // Просим у драйвера следующую свободную картинку
        let acquire_sem = self.image_available[self.current_frame % self.image_available.len()];
        let acquired = unsafe {
            ctx.swapchain_loader.acquire_next_image(
                self.handle,
                u64::MAX,
                acquire_sem,
                vk::Fence::null(),
            )
        };

        let index = match acquired {
            Ok((i, _)) => i,
            // OUT_OF_DATE — окно изменилось, надо пересоздать swapchain
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.needs_recreate = true;
                return Ok(false);
            }
            Err(e) => return Err(vk_err(e)),
        };

        unsafe { ctx.device.reset_fences(&[fence]) }.map_err(vk_err)?;

        // Готовим буфер команд к перезаписи
        let cmd = self.command_buffers[self.current_frame];
        unsafe {
            ctx.device
                .reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty())
        }
        .map_err(vk_err)?;
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { ctx.device.begin_command_buffer(cmd, &begin) }.map_err(vk_err)?;

        self.image_index = index;
        Ok(true)
    }

    /// Буфер команд текущего кадра — сюда пишем draw-команды
    pub fn cmd(&self) -> vk::CommandBuffer {
        self.command_buffers[self.current_frame]
    }

    /// Индекс кадра в полёте — по нему выбираем per-frame ресурсы (uniform-буферы)
    pub fn frame_index(&self) -> usize {
        self.current_frame
    }

    /// Конец кадра: отправляем команды на GPU и показываем картинку
    pub fn end_frame(&mut self, ctx: &VkContext) -> Result<()> {
        let cmd = self.command_buffers[self.current_frame];
        unsafe { ctx.device.end_command_buffer(cmd) }.map_err(vk_err)?;

        let wait_sem = self.image_available[self.current_frame % self.image_available.len()];
        // Индекс картинки, а не кадра: этот семафор ждёт именно present
        let signal_sem = self.render_finished[self.image_index as usize];
        // Ждём только на этапе color attachment output — раньше ждать не нужно
        let wait_stage = vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT;

        let submit = vk::SubmitInfo::default()
            .wait_semaphores(std::slice::from_ref(&wait_sem))
            .wait_dst_stage_mask(std::slice::from_ref(&wait_stage))
            .command_buffers(std::slice::from_ref(&cmd))
            .signal_semaphores(std::slice::from_ref(&signal_sem));

        unsafe {
            ctx.device.queue_submit(
                ctx.queue,
                std::slice::from_ref(&submit),
                self.in_flight[self.current_frame],
            )
        }
        .map_err(vk_err)?;

        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&signal_sem))
            .swapchains(std::slice::from_ref(&self.handle))
            .image_indices(std::slice::from_ref(&self.image_index));

        match unsafe { ctx.swapchain_loader.queue_present(ctx.queue, &present) } {
            Ok(_) => {}
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) | Err(vk::Result::SUBOPTIMAL_KHR) => {
                self.needs_recreate = true;
            }
            Err(e) => return Err(vk_err(e)),
        }

        // Переходим к следующему слоту кадра
        self.current_frame = (self.current_frame + 1) % FRAMES_IN_FLIGHT;
        Ok(())
    }

    /// Пересоздание при изменении размера окна
    pub fn recreate(&mut self, ctx: &VkContext, width: u32, height: u32) -> Result<()> {
        // Нельзя пересоздавать, пока GPU работает со старыми картинками
        unsafe { ctx.device.device_wait_idle() }.map_err(vk_err)?;

        // Убиваем старые view (сами images принадлежат swapchain, их не трогаем)
        for &v in &self.views {
            unsafe { ctx.device.destroy_image_view(v, None) };
        }
        for &s in &self.image_available {
            unsafe { ctx.device.destroy_semaphore(s, None) };
        }
        for &s in &self.render_finished {
            unsafe { ctx.device.destroy_semaphore(s, None) };
        }

        let old = self.handle;
        let (handle, images, format, extent) = create_chain(ctx, width, height, old)?;
        // Старый swapchain уничтожаем только после создания нового
        unsafe { ctx.swapchain_loader.destroy_swapchain(old, None) };

        self.handle = handle;
        self.images = images;
        self.format = format;
        self.extent = extent;
        self.views = create_views(ctx, &self.images, format)?;

        let sem_info = vk::SemaphoreCreateInfo::default();
        self.image_available = Vec::new();
        for _ in 0..self.images.len() {
            self.image_available
                .push(unsafe { ctx.device.create_semaphore(&sem_info, None) }.map_err(vk_err)?);
        }

        // Число картинок могло измениться — пересоздаём и render_finished
        self.render_finished = Vec::new();
        for _ in 0..self.images.len() {
            self.render_finished
                .push(unsafe { ctx.device.create_semaphore(&sem_info, None) }.map_err(vk_err)?);
        }

        self.needs_recreate = false;
        enex_core::info!("Swapchain пересоздан: {}x{}", extent.width, extent.height);
        Ok(())
    }
}

impl Swapchain {
    /// Явное освобождение. Вызывать ДО уничтожения VkContext.
    pub fn destroy(&mut self, ctx: &VkContext) {
        unsafe {
            let dev = &ctx.device;
            let _ = dev.device_wait_idle();
            for &v in &self.views {
                dev.destroy_image_view(v, None);
            }
            for &s in &self.image_available {
                dev.destroy_semaphore(s, None);
            }
            for &s in &self.render_finished {
                dev.destroy_semaphore(s, None);
            }
            for &f in &self.in_flight {
                dev.destroy_fence(f, None);
            }
            dev.destroy_command_pool(self.command_pool, None);
            ctx.swapchain_loader.destroy_swapchain(self.handle, None);
        }
    }
}

// --- Вспомогательные функции создания ---

fn create_chain(
    ctx: &VkContext,
    width: u32,
    height: u32,
    old: vk::SwapchainKHR,
) -> Result<(vk::SwapchainKHR, Vec<vk::Image>, vk::Format, vk::Extent2D)> {
    // Что умеет наша поверхность
    let caps = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_capabilities(ctx.physical_device, ctx.surface)
    }
    .map_err(vk_err)?;
    let formats = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_formats(ctx.physical_device, ctx.surface)
    }
    .map_err(vk_err)?;
    let present_modes = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_present_modes(ctx.physical_device, ctx.surface)
    }
    .map_err(vk_err)?;

    // Формат: предпочитаем BGRA8 sRGB — стандарт для корректной гаммы
    let surface_format = formats
        .iter()
        .find(|f| {
            f.format == vk::Format::B8G8R8A8_SRGB
                && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
        })
        .copied()
        .unwrap_or(formats[0]);

    // Режим вывода: MAILBOX = без разрывов и без ожидания вертикалки (низкая задержка)
    let present_mode = if present_modes.contains(&vk::PresentModeKHR::MAILBOX) {
        vk::PresentModeKHR::MAILBOX
    } else {
        vk::PresentModeKHR::FIFO // FIFO есть всегда, это vsync
    };

    // Размер: если драйвер задаёт жёстко (current_extent != MAX) — берём его
    let extent = if caps.current_extent.width != u32::MAX {
        caps.current_extent
    } else {
        vk::Extent2D {
            width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
            height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
        }
    };

    // Хотим на одну картинку больше минимума, чтобы не ждать драйвер
    let mut image_count = caps.min_image_count + 1;
    if caps.max_image_count > 0 && image_count > caps.max_image_count {
        image_count = caps.max_image_count;
    }

    let info = vk::SwapchainCreateInfoKHR::default()
        .surface(ctx.surface)
        .min_image_count(image_count)
        .image_format(surface_format.format)
        .image_color_space(surface_format.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        // COLOR_ATTACHMENT — рисуем в картинку; TRANSFER_DST — разрешаем clear/blit
        .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .pre_transform(caps.current_transform)
        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
        .present_mode(present_mode)
        .clipped(true)
        .old_swapchain(old);

    let handle = unsafe { ctx.swapchain_loader.create_swapchain(&info, None) }.map_err(vk_err)?;
    let images = unsafe { ctx.swapchain_loader.get_swapchain_images(handle) }.map_err(vk_err)?;

    Ok((handle, images, surface_format.format, extent))
}

/// ImageView — "как смотреть на Image". Без него нельзя рисовать в картинку.
fn create_views(
    ctx: &VkContext,
    images: &[vk::Image],
    format: vk::Format,
) -> Result<Vec<vk::ImageView>> {
    let mut views = Vec::with_capacity(images.len());
    for &img in images {
        let info = vk::ImageViewCreateInfo::default()
            .image(img)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        views.push(unsafe { ctx.device.create_image_view(&info, None) }.map_err(vk_err)?);
    }
    Ok(views)
}
