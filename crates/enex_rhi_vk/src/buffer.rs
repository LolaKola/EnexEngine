//! Буферы GPU: выделение памяти и загрузка данных из CPU.
//! Памятью управляет gpu-allocator: он делает субаллокации,
//! а не выделяет VkDeviceMemory на каждый буфер (так делать нельзя — лимит драйвера).

use crate::instance::VkContext;
use crate::util::vk_err;
use ash::vk;
use enex_core::error::{EnexError, Result};
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{
    Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc,
};

/// Создаём аллокатор один раз на всё приложение
pub fn create_allocator(ctx: &VkContext) -> Result<Allocator> {
    Allocator::new(&AllocatorCreateDesc {
        instance: ctx.instance.clone(),
        device: ctx.device.clone(),
        physical_device: ctx.physical_device,
        debug_settings: Default::default(),
        // buffer_device_address включим в Фазе 9 (RTX), сейчас не нужен
        buffer_device_address: false,
        allocation_sizes: Default::default(),
    })
    .map_err(|e| EnexError::Render(format!("Не создан аллокатор GPU: {e}")))
}

pub struct Buffer {
    pub handle: vk::Buffer,
    pub size: u64,
    /// None только после destroy — чтобы не освободить память дважды
    allocation: Option<Allocation>,
}

impl Buffer {
    /// Записать данные в CPU-видимую память буфера.
    /// Для device-local буферов вернёт ошибку — туда пишут только копированием.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        let alloc = self
            .allocation
            .as_mut()
            .ok_or_else(|| EnexError::Render("Буфер уже уничтожен".into()))?;
        let dst = alloc
            .mapped_slice_mut()
            .ok_or_else(|| EnexError::Render("Память буфера не видна CPU".into()))?;
        if data.len() > dst.len() {
            return Err(EnexError::Render("Данные больше размера буфера".into()));
        }
        dst[..data.len()].copy_from_slice(data);
        // TODO(Фаза 2.4): для non-coherent памяти нужен flush — важно на Android
        Ok(())
    }

    /// Освобождение. Вызывать ДО уничтожения аллокатора и VkContext.
    pub fn destroy(&mut self, ctx: &VkContext, allocator: &mut Allocator) {
        unsafe { ctx.device.destroy_buffer(self.handle, None) };
        if let Some(alloc) = self.allocation.take() {
            if let Err(e) = allocator.free(alloc) {
                enex_core::error!("Не удалось освободить память буфера: {e}");
            }
        }
    }
}

/// Создать пустой буфер нужного размера в нужном типе памяти
pub fn create_buffer(
    ctx: &VkContext,
    allocator: &mut Allocator,
    name: &str,
    size: u64,
    usage: vk::BufferUsageFlags,
    location: MemoryLocation,
) -> Result<Buffer> {
    let info = vk::BufferCreateInfo::default()
        .size(size)
        .usage(usage)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let handle = unsafe { ctx.device.create_buffer(&info, None) }.map_err(vk_err)?;

    // Драйвер говорит, сколько памяти и с каким выравниванием нужно
    let req = unsafe { ctx.device.get_buffer_memory_requirements(handle) };

    let allocation = allocator
        .allocate(&AllocationCreateDesc {
            name,
            requirements: req,
            location,
            linear: true, // буферы всегда линейные (в отличие от tiled-текстур)
            allocation_scheme: AllocationScheme::GpuAllocatorManaged,
        })
        .map_err(|e| EnexError::Render(format!("Не выделилась память для {name}: {e}")))?;

    // Связываем буфер с куском памяти (обязательно с offset субаллокации!)
    unsafe {
        ctx.device
            .bind_buffer_memory(handle, allocation.memory(), allocation.offset())
    }
    .map_err(vk_err)?;

    Ok(Buffer {
        handle,
        size,
        allocation: Some(allocation),
    })
}

/// Загрузить данные в быструю память GPU.
/// Путь: CPU → staging-буфер → (команда копирования) → device-local буфер.
pub fn upload_buffer(
    ctx: &VkContext,
    allocator: &mut Allocator,
    name: &str,
    data: &[u8],
    usage: vk::BufferUsageFlags,
) -> Result<Buffer> {
    let size = data.len() as u64;

    // 1. Временный буфер, видимый CPU
    let mut staging = create_buffer(
        ctx,
        allocator,
        "staging",
        size,
        vk::BufferUsageFlags::TRANSFER_SRC,
        MemoryLocation::CpuToGpu,
    )?;
    staging.write(data)?;

    // 2. Постоянный буфер в памяти видеокарты
    let dst = create_buffer(
        ctx,
        allocator,
        name,
        size,
        usage | vk::BufferUsageFlags::TRANSFER_DST,
        MemoryLocation::GpuOnly,
    )?;

    // 3. Копируем и ждём завершения
    let region = vk::BufferCopy {
        src_offset: 0,
        dst_offset: 0,
        size,
    };
    ctx.one_time_submit(|cmd| unsafe {
        ctx.device
            .cmd_copy_buffer(cmd, staging.handle, dst.handle, &[region]);
    })?;

    // 4. Staging больше не нужен
    staging.destroy(ctx, allocator);
    Ok(dst)
}
