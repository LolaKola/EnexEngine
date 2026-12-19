//! Создание Vulkan Instance, подключение validation layers,
//! выбор физического устройства (GPU) и создание логического Device.

use ash::{Entry, vk};
use enex_core::error::{EnexError, Result};
use enex_rhi::{DeviceCaps, RenderContext};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::ffi::{CStr, CString};

use crate::util::{handle_err, version_string, vk_err};

/// Всё, что нужно от Vulkan на уровне "устройства".
/// Порядок полей важен: Drop идёт сверху вниз, поэтому entry — последний.
pub struct VkContext {
    // Swapchain уничтожается ПЕРВЫМ, поэтому его поля идут выше device
    pub swapchain_loader: ash::khr::swapchain::Device,
    pub surface_loader: ash::khr::surface::Instance,
    pub surface: vk::SurfaceKHR,

    pub device: ash::Device, // логическое устройство
    pub physical_device: vk::PhysicalDevice,
    pub queue: vk::Queue,  // очередь для команд
    pub queue_family: u32, // индекс семейства очередей
    /// Пул для разовых команд: загрузка буферов/текстур на GPU
    pub transfer_pool: vk::CommandPool,
    pub caps: DeviceCaps,
    /// Фактическая версия instance (нужна для dynamic rendering, Фаза 1.4)
    pub api_version: u32,
    pub instance: ash::Instance,
    debug_utils: Option<ash::ext::debug_utils::Instance>,
    debug_messenger: Option<vk::DebugUtilsMessengerEXT>,
    _entry: Entry, // загрузчик Vulkan, должен пережить всё
}

impl VkContext {
    pub fn new(
        window: &dyn HasWindowHandle,
        display: &dyn HasDisplayHandle,
        app_name: &str,
        validation: bool,
    ) -> Result<Self> {
        // --- 1. Загружаем библиотеку Vulkan ---
        let entry = unsafe { Entry::load() }
            .map_err(|e| EnexError::Render(format!("Не найден Vulkan loader: {e}")))?;

        // --- 2. Проверяем версию API драйвера ---

        // try_ версия безопасна даже на Vulkan 1.0 (обычная паникует)
        let api_version = unsafe { entry.try_enumerate_instance_version() }
            .map_err(vk_err)?
            .unwrap_or(vk::API_VERSION_1_0);

        enex_core::info!("Vulkan API драйвера: {}", version_string(api_version));

        // Целимся в 1.3 (dynamic rendering), но не выше возможностей драйвера
        let requested_api = api_version.min(vk::API_VERSION_1_3);
        if requested_api < vk::API_VERSION_1_3 {
            return Err(EnexError::Render(format!(
                "Нужен Vulkan 1.3, драйвер даёт только {}",
                version_string(api_version)
            )));
        }

        // --- 2.5. Расширения для работы с окном (Win32 / Xlib / Wayland / Android) ---
        // ask берёт нужные расширения у winit через raw-window-handle.
        // Благодаря этому здесь нет ни одного #ifdef под платформу.
        let surface_exts = ash_window::enumerate_required_extensions(
            display.display_handle().map_err(handle_err)?.as_raw(),
        )
        .map_err(|e| EnexError::Render(format!("Нет поддержки окна: {e}")))?;

        // --- 3. Собираем список нужных расширений и слоёв ---
        let app_name_c = CString::new(app_name).unwrap();
        let engine_name_c = c"Enex Engine";

        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name_c)
            .application_version(vk::make_api_version(0, 0, 1, 0))
            .engine_name(engine_name_c)
            .engine_version(vk::make_api_version(0, 0, 1, 0))
            // Версия instance: 1.3 (нужен dynamic rendering)
            .api_version(requested_api);

        // c_char вместо i8: на Android/ARM c_char = u8, жёсткий i8 там не соберётся
        let mut extensions: Vec<*const std::ffi::c_char> = surface_exts.to_vec();
        let mut layers: Vec<*const std::ffi::c_char> = Vec::new();

        if validation {
            // Слой проверки ошибок — обязателен в разработке
            let available =
                unsafe { entry.enumerate_instance_layer_properties() }.map_err(vk_err)?;
            let wanted = c"VK_LAYER_KHRONOS_validation";
            let found = available
                .iter()
                .any(|l| unsafe { CStr::from_ptr(l.layer_name.as_ptr()) == wanted });

            if found {
                layers.push(wanted.as_ptr());
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
                enex_core::info!("Validation layers: ВКЛ");
            } else {
                enex_core::warn!("Validation layer не найден — проверь установку Vulkan SDK");
            }
        }

        let create_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_layer_names(&layers)
            .enabled_extension_names(&extensions);

        // --- 4. Создаём Instance ---
        let instance = unsafe { entry.create_instance(&create_info, None) }.map_err(vk_err)?;

        // --- 5. Настраиваем приём сообщений об ошибках ---
        let (debug_utils, debug_messenger) = if validation && !layers.is_empty() {
            let utils = ash::ext::debug_utils::Instance::new(&entry, &instance);
            let msg_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                .message_severity(
                    vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                        | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
                )
                .message_type(
                    vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                        | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                        | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
                )
                .pfn_user_callback(Some(debug_callback));

            let messenger =
                unsafe { utils.create_debug_utils_messenger(&msg_info, None) }.map_err(vk_err)?;
            (Some(utils), Some(messenger))
        } else {
            (None, None)
        };

        // --- 6. Создаём поверхность окна (surface) ---
        let surface_loader = ash::khr::surface::Instance::new(&entry, &instance);
        let surface = unsafe {
            ash_window::create_surface(
                &entry,
                &instance,
                display.display_handle().map_err(handle_err)?.as_raw(),
                window.window_handle().map_err(handle_err)?.as_raw(),
                None,
            )
        }
        .map_err(|e| EnexError::Render(format!("Не удалось создать surface: {e}")))?;

        // --- 6.5. Выбираем GPU: он обязан уметь выводить картинку в это окно ---
        let (physical_device, caps, queue_family) =
            pick_physical_device(&instance, &surface_loader, surface)?;

        // --- 7. Создаём логическое устройство и одну очередь ---
        let priorities = [1.0f32];
        let queue_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family)
            .queue_priorities(&priorities);

        // Swapchain — обязательное расширение: без него нет вывода на экран
        let device_exts = [ash::khr::swapchain::NAME.as_ptr()];

        // Проверяем, что dynamic rendering реально поддерживается
        let mut feat13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut feat2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut feat13);
        unsafe { instance.get_physical_device_features2(physical_device, &mut feat2) };
        if feat13.dynamic_rendering != vk::TRUE {
            return Err(EnexError::Render(
                "GPU не поддерживает dynamic rendering".into(),
            ));
        }

        // Включаем фичи: dynamic rendering + anisotropy + descriptor indexing (bindless)
        let mut enable13 = vk::PhysicalDeviceVulkan13Features::default().dynamic_rendering(true);
        let mut enable_features = vk::PhysicalDeviceFeatures2::default()
            .features(vk::PhysicalDeviceFeatures::default().sampler_anisotropy(true))
            .push_next(&mut enable13);

        let device_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(std::slice::from_ref(&queue_info))
            .enabled_extension_names(&device_exts)
            .push_next(&mut enable_features);

        let device = unsafe { instance.create_device(physical_device, &device_info, None) }
            .map_err(vk_err)?;
        let swapchain_loader = ash::khr::swapchain::Device::new(&instance, &device);
        let queue = unsafe { device.get_device_queue(queue_family, 0) };

        // TRANSIENT: буферы команд живут недолго, драйвер может их переиспользовать
        let transfer_pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(queue_family)
            .flags(vk::CommandPoolCreateFlags::TRANSIENT);
        let transfer_pool =
            unsafe { device.create_command_pool(&transfer_pool_info, None) }.map_err(vk_err)?;

        Ok(Self {
            device,
            physical_device,
            queue,
            queue_family,
            transfer_pool,
            caps,
            api_version,
            swapchain_loader,
            surface_loader,
            surface,
            instance,
            debug_utils,
            debug_messenger,
            _entry: entry,
        })
    }
}

impl VkContext {
    /// Разовая отправка команд на GPU с ожиданием завершения.
    /// Используется при загрузке данных: staging → device-local память.
    /// Команды записываются внутри лямбды.
    pub fn one_time_submit<F: FnOnce(vk::CommandBuffer)>(&self, record: F) -> Result<()> {
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.transfer_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cmd = unsafe { self.device.allocate_command_buffers(&alloc_info) }.map_err(vk_err)?[0];

        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { self.device.begin_command_buffer(cmd, &begin) }.map_err(vk_err)?;
        record(cmd); // сюда пользователь пишет свои команды
        unsafe { self.device.end_command_buffer(cmd) }.map_err(vk_err)?;

        // Fence нужен, чтобы дождаться копирования перед удалением staging
        let fence = unsafe {
            self.device
                .create_fence(&vk::FenceCreateInfo::default(), None)
        }
        .map_err(vk_err)?;
        let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd));
        unsafe {
            self.device
                .queue_submit(self.queue, std::slice::from_ref(&submit), fence)
        }
        .map_err(vk_err)?;
        unsafe { self.device.wait_for_fences(&[fence], true, u64::MAX) }.map_err(vk_err)?;

        unsafe {
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.transfer_pool, &[cmd]);
        }
        Ok(())
    }

    /// Дождаться, пока GPU закончит все отправленные команды.
    /// Вызывать перед массовым удалением ресурсов (выход, смена уровня).
    pub fn wait_idle(&self) {
        unsafe {
            let _ = self.device.device_wait_idle();
        }
    }
}

impl RenderContext for VkContext {
    fn caps(&self) -> &DeviceCaps {
        &self.caps
    }
}

/// Уничтожаем Vulkan-ресурсы в обратном порядке зависимостей:
/// очередь простаивает → command pool → device → surface → debug messenger → instance.
impl Drop for VkContext {
    fn drop(&mut self) {
        unsafe {
            // Сначала дожидаемся завершения всех операций GPU.
            let _ = self.device.device_wait_idle();

            // Command pool — дочерний объект device, поэтому уничтожаем его до device.
            self.device.destroy_command_pool(self.transfer_pool, None);

            // Swapchain и остальные device-ресурсы должны быть освобождены владельцами
            // до Drop VkContext; только после этого можно уничтожить само устройство.
            self.device.destroy_device(None);

            // Surface связан со swapchain и должен жить до уничтожения device-side объектов.
            self.surface_loader.destroy_surface(self.surface, None);

            // Debug messenger зависит от instance и уничтожается перед ним.
            if let (Some(utils), Some(msg)) = (&self.debug_utils, self.debug_messenger) {
                utils.destroy_debug_utils_messenger(msg, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

/// Выбор GPU: предпочитаем дискретную карту с graphics-очередью
fn pick_physical_device(
    instance: &ash::Instance,
    surface_loader: &ash::khr::surface::Instance,
    surface: vk::SurfaceKHR,
) -> Result<(vk::PhysicalDevice, DeviceCaps, u32)> {
    let devices = unsafe { instance.enumerate_physical_devices() }.map_err(vk_err)?;
    if devices.is_empty() {
        return Err(EnexError::Render("Не найдено ни одного Vulkan GPU".into()));
    }

    let mut best: Option<(vk::PhysicalDevice, DeviceCaps, u32, i32)> = None;

    for pd in devices {
        let props = unsafe { instance.get_physical_device_properties(pd) };
        let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();

        // Ищем семейство очередей с поддержкой графики
        let queue_props = unsafe { instance.get_physical_device_queue_family_properties(pd) };

        // Очередь должна уметь и рисовать, и выводить в наше окно
        let Some(qf) = queue_props.iter().enumerate().position(|(i, q)| {
            q.queue_flags.contains(vk::QueueFlags::GRAPHICS)
                && q.queue_count > 0
                && unsafe {
                    surface_loader
                        .get_physical_device_surface_support(pd, i as u32, surface)
                        .unwrap_or(false)
                }
        }) else {
            continue;
        };

        let is_discrete = props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU;

        // Детект поддержки ray tracing (для будущего RTX)
        let exts =
            unsafe { instance.enumerate_device_extension_properties(pd) }.unwrap_or_default();
        let has_rt = exts
            .iter()
            .any(|e| unsafe { CStr::from_ptr(e.extension_name.as_ptr()) == c"VK_KHR_ray_query" });

        // Простая система очков: дискретная карта важнее всего
        let score = if is_discrete { 1000 } else { 100 };

        let caps = DeviceCaps {
            api_version: props.api_version,
            device_name: name.clone(),
            is_discrete,
            supports_ray_tracing: has_rt,
        };

        enex_core::info!(
            "GPU: {} | {} | RT: {}",
            name,
            if is_discrete {
                "discrete"
            } else {
                "integrated/other"
            },
            has_rt
        );

        if best.as_ref().map_or(true, |b| score > b.3) {
            best = Some((pd, caps, qf as u32, score));
        }
    }

    let (pd, caps, qf, _) =
        best.ok_or_else(|| EnexError::Render("Нет GPU с graphics-очередью".into()))?;
    enex_core::info!("Выбран GPU: {}", caps.device_name);
    Ok((pd, caps, qf))
}

/// Сюда Vulkan присылает ошибки валидации
unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user_data: *mut std::ffi::c_void,
) -> vk::Bool32 {
    let message = unsafe { CStr::from_ptr((*data).p_message) }.to_string_lossy();
    if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
        enex_core::error!("[Vulkan] {}", message);
    } else {
        enex_core::warn!("[Vulkan] {}", message);
    }
    vk::FALSE // FALSE = не прерывать вызов
}
