//! Тестовая игра-полигон.
//! Сейчас: куб с текстурой (PNG → мипмапы → sampler) + свободная камера.

use ash::vk;
use enex_core::glam::{Mat4, Vec3};
use enex_platform::input::Input;
use enex_platform::window::EnexWindow;
use enex_platform::{App, WindowConfig};
use enex_rhi_vk::{
    Allocator, Buffer, DepthBuffer, DescriptorLayout, DescriptorPool, FRAMES_IN_FLIGHT,
    GraphicsPipeline, GraphicsPipelineDesc, MemoryLocation, Swapchain, Texture, VkContext,
    create_allocator, create_buffer, upload_buffer, write_texture_array, write_uniform_buffer,
};
use winit::keyboard::KeyCode;

const MOUSE_SENS: f32 = 0.0025;
const MOVE_SPEED: f32 = 3.0;

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 3],
    color: [f32; 3],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CameraUniform {
    mvp: [[f32; 4]; 4],
}

/// UV для 4 углов грани: (0,0),(1,0),(1,1),(0,1)
const UV: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// Строим куб программно: 6 граней x 4 вершины
fn build_cube() -> (Vec<Vertex>, Vec<u32>) {
    // Центры-цвета граней и их базовые координаты
    let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
        // -Z
        (
            [
                [-0.5, -0.5, -0.5],
                [0.5, -0.5, -0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5],
            ],
            [1.0, 0.4, 0.4],
        ),
        // +Z
        (
            [
                [0.5, -0.5, 0.5],
                [-0.5, -0.5, 0.5],
                [-0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
            ],
            [0.4, 1.0, 0.4],
        ),
        // +X
        (
            [
                [0.5, -0.5, -0.5],
                [0.5, -0.5, 0.5],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, -0.5],
            ],
            [0.4, 0.4, 1.0],
        ),
        // -X
        (
            [
                [-0.5, -0.5, 0.5],
                [-0.5, -0.5, -0.5],
                [-0.5, 0.5, -0.5],
                [-0.5, 0.5, 0.5],
            ],
            [1.0, 1.0, 0.4],
        ),
        // +Y
        (
            [
                [-0.5, 0.5, -0.5],
                [0.5, 0.5, -0.5],
                [0.5, 0.5, 0.5],
                [-0.5, 0.5, 0.5],
            ],
            [1.0, 0.4, 1.0],
        ),
        // -Y
        (
            [
                [-0.5, -0.5, 0.5],
                [0.5, -0.5, 0.5],
                [0.5, -0.5, -0.5],
                [-0.5, -0.5, -0.5],
            ],
            [0.4, 1.0, 1.0],
        ),
    ];
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    for (corners, color) in faces {
        let base = verts.len() as u32;
        for (i, c) in corners.iter().enumerate() {
            verts.push(Vertex {
                pos: *c,
                color,
                uv: UV[i],
            });
        }
        idx.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 3, base]);
    }
    (verts, idx)
}

fn vertex_bindings() -> [vk::VertexInputBindingDescription; 1] {
    [vk::VertexInputBindingDescription {
        binding: 0,
        stride: std::mem::size_of::<Vertex>() as u32,
        input_rate: vk::VertexInputRate::VERTEX,
    }]
}
fn vertex_attributes() -> [vk::VertexInputAttributeDescription; 3] {
    [
        vk::VertexInputAttributeDescription {
            location: 0,
            binding: 0,
            format: vk::Format::R32G32B32_SFLOAT,
            offset: std::mem::offset_of!(Vertex, pos) as u32,
        },
        vk::VertexInputAttributeDescription {
            location: 1,
            binding: 0,
            format: vk::Format::R32G32B32_SFLOAT,
            offset: std::mem::offset_of!(Vertex, color) as u32,
        },
        vk::VertexInputAttributeDescription {
            location: 2,
            binding: 0,
            format: vk::Format::R32G32_SFLOAT,
            offset: std::mem::offset_of!(Vertex, uv) as u32,
        },
    ]
}
fn bytes_of<T>(data: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, std::mem::size_of_val(data)) }
}

struct Camera {
    pos: Vec3,
    yaw: f32,
    pitch: f32,
}
impl Camera {
    fn view(&self) -> Mat4 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(sy * cp, sp, -cy * cp);
        Mat4::look_at_rh(self.pos, self.pos + forward, Vec3::Y)
    }
}

struct Sandbox {
    fps_timer: f32,
    frames: u64,
    angle: f32,
    cam: Camera,
    ctx: Option<VkContext>,
    allocator: Option<Allocator>,
    swapchain: Option<Swapchain>,
    depth: Option<DepthBuffer>,
    pipeline: Option<GraphicsPipeline>,
    vertex_buffer: Option<Buffer>,
    index_buffer: Option<Buffer>,
    index_count: u32,
    texture: Option<Texture>,
    texture2: Option<Texture>,
    uniform_buffers: Vec<Buffer>,
    descriptor_layout: Option<DescriptorLayout>,
    descriptor_pool: Option<DescriptorPool>,
    descriptor_sets: Vec<vk::DescriptorSet>,
    size: (u32, u32),
    resized: bool,
    clear_color: [f32; 4],
    use_second_texture: bool,
    graph: Option<enex_render::RenderGraph>,
    plan: Option<enex_render::GraphPlan>,
}

impl Sandbox {
    fn recreate_swapchain(&mut self) {
        let Some(ctx) = self.ctx.as_ref() else { return };
        if let Some(sc) = self.swapchain.as_mut() {
            if sc.recreate(ctx, self.size.0, self.size.1).is_err() {
                return;
            }
        }
        if let (Some(alloc), Some(depth)) = (self.allocator.as_mut(), self.depth.as_mut()) {
            depth.destroy(ctx, alloc);
            if let Ok(d) = DepthBuffer::new(ctx, alloc, self.size.0, self.size.1) {
                *depth = d;
            }
        }
    }
}

impl App for Sandbox {
    fn init(&mut self, window: &EnexWindow) {
        self.size = window.size();
        enex_core::info!("Окно {:?} | ПКМ — обзор, WASD — движение", self.size);

        let ctx = match VkContext::new(window, window, "Enex Sandbox", cfg!(debug_assertions)) {
            Ok(c) => c,
            Err(e) => {
                enex_core::error!("{e}");
                return;
            }
        };
        let mut allocator = match create_allocator(&ctx) {
            Ok(a) => a,
            Err(e) => {
                enex_core::error!("{e}");
                return;
            }
        };

        // Меш
        let (cube_v, cube_i) = build_cube();
        let vb = upload_buffer(
            &ctx,
            &mut allocator,
            "cube v",
            bytes_of(&cube_v),
            vk::BufferUsageFlags::VERTEX_BUFFER,
        );
        let ib = upload_buffer(
            &ctx,
            &mut allocator,
            "cube i",
            bytes_of(&cube_i),
            vk::BufferUsageFlags::INDEX_BUFFER,
        );
        match (vb, ib) {
            (Ok(vb), Ok(ib)) => {
                self.vertex_buffer = Some(vb);
                self.index_buffer = Some(ib);
                self.index_count = cube_i.len() as u32;
            }
            (Err(e), _) | (_, Err(e)) => {
                enex_core::error!("Меш: {e}");
                return;
            }
        }

        // PNG вшит в бинарник: работает и на Windows, и внутри APK на Android
        let png_bytes: &[u8] = include_bytes!("../../../assets/textures/checker.png");
        let tex = match image::load_from_memory(png_bytes) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                Texture::new(&ctx, &mut allocator, rgba.as_raw(), w, h)
            }
            Err(e) => Err(enex_core::error::EnexError::Render(format!("PNG: {e}"))),
        };

        let texture = match tex {
            Ok(t) => t,
            Err(e) => {
                enex_core::error!("Текстура: {e}");
                return;
            }
        };

        // UBO
        let ubo_size = std::mem::size_of::<CameraUniform>() as u64;
        for i in 0..FRAMES_IN_FLIGHT {
            match create_buffer(
                &ctx,
                &mut allocator,
                "ubo",
                ubo_size,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
            ) {
                Ok(b) => self.uniform_buffers.push(b),
                Err(e) => {
                    enex_core::error!("UBO {i}: {e}");
                    return;
                }
            }
        }

        // Layout: binding 0 = uniform (vertex), binding 1 = текстура (fragment)
        let bindings = [
            vk::DescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1,
                stage_flags: vk::ShaderStageFlags::VERTEX,
                ..Default::default()
            },
            vk::DescriptorSetLayoutBinding {
                binding: 1,
                descriptor_type: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: 2, // массив из 2 текстур
                stage_flags: vk::ShaderStageFlags::FRAGMENT,
                ..Default::default()
            },
        ];

        let layout = match DescriptorLayout::new(&ctx, &bindings) {
            Ok(l) => l,
            Err(e) => {
                enex_core::error!("Layout: {e}");
                return;
            }
        };
        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: FRAMES_IN_FLIGHT as u32,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: FRAMES_IN_FLIGHT as u32 * 2,
            },
        ];
        let pool = match DescriptorPool::new(&ctx, FRAMES_IN_FLIGHT as u32, &pool_sizes) {
            Ok(p) => p,
            Err(e) => {
                enex_core::error!("Pool: {e}");
                return;
            }
        };
        match pool.allocate(&ctx, &vec![layout.handle; FRAMES_IN_FLIGHT]) {
            Ok(sets) => {
                for (i, &set) in sets.iter().enumerate() {
                    write_uniform_buffer(&ctx, set, 0, self.uniform_buffers[i].handle, ubo_size);
                    let tex_view = texture.view;
                    let tex_sampler = texture.sampler;
                    let tex2_view = self.texture2.as_ref().map_or(texture.view, |t| t.view);
                    let tex2_sampler = self
                        .texture2
                        .as_ref()
                        .map_or(texture.sampler, |t| t.sampler);
                    write_texture_array(
                        &ctx,
                        set,
                        1,
                        &[tex_view, tex2_view],
                        &[tex_sampler, tex2_sampler],
                    );
                }
                self.descriptor_sets = sets;
            }
            Err(e) => {
                enex_core::error!("Sets: {e}");
                return;
            }
        }

        // Swapchain → depth → pipeline
        let sc = match Swapchain::new(&ctx, self.size.0, self.size.1) {
            Ok(sc) => sc,
            Err(e) => {
                enex_core::error!("Swapchain: {e}");
                return;
            }
        };
        let depth = match DepthBuffer::new(&ctx, &mut allocator, sc.extent.width, sc.extent.height)
        {
            Ok(d) => d,
            Err(e) => {
                enex_core::error!("Depth: {e}");
                return;
            }
        };
        let vb_d = vertex_bindings();
        let va_d = vertex_attributes();
        let desc = GraphicsPipelineDesc {
            vert_spv: enex_shaders::get("mesh.vert").expect("mesh.vert"),
            frag_spv: enex_shaders::get("mesh.frag").expect("mesh.frag"),
            color_format: sc.format,
            vertex_bindings: &vb_d,
            vertex_attributes: &va_d,
            set_layouts: &[layout.handle],
            depth_format: Some(depth.format),
            depth_test: true,
        };
        match GraphicsPipeline::new(&ctx, &desc) {
            Ok(p) => self.pipeline = Some(p),
            Err(e) => enex_core::error!("Pipeline: {e}"),
        }

        self.texture = Some(texture);

        // Вторая текстура: инвертированная шахматка
        let tex2_data: Vec<u8> = (0..256 * 256)
            .flat_map(|i| {
                let x = i % 256;
                let y = i / 256;
                let checker = ((x / 32) + (y / 32)) % 2 == 0;
                if checker {
                    vec![255, 165, 0, 255]
                } else {
                    vec![0, 0, 139, 255]
                }
            })
            .collect();
        let tex2 = match Texture::new(&ctx, &mut allocator, &tex2_data, 256, 256) {
            Ok(t) => t,
            Err(e) => {
                enex_core::error!("Текстура 2: {e}");
                return;
            }
        };
        self.texture2 = Some(tex2);

        self.depth = Some(depth);
        self.descriptor_layout = Some(layout);
        self.descriptor_pool = Some(pool);
        self.swapchain = Some(sc);
        self.allocator = Some(allocator);
        self.ctx = Some(ctx);
    }

    fn update(&mut self, delta: f32, input: &Input) -> bool {
        if input.just_pressed(KeyCode::Escape) {
            return true;
        }

        if input.just_pressed(KeyCode::KeyT) {
            self.use_second_texture = !self.use_second_texture;
            enex_core::info!(
                "Текстура: {}",
                if self.use_second_texture {
                    "2 (оранжевая)"
                } else {
                    "1 (шахматка)"
                }
            );
        }

        if input.is_right_down() {
            let (dx, dy) = input.mouse_delta();
            self.cam.yaw += dx * MOUSE_SENS;
            self.cam.pitch = (self.cam.pitch - dy * MOUSE_SENS).clamp(-1.55, 1.55);
        }
        let (sy, cy) = self.cam.yaw.sin_cos();
        let fwd = Vec3::new(sy, 0.0, -cy);
        let right = Vec3::new(cy, 0.0, sy);
        let mut m = Vec3::ZERO;
        if input.is_down(KeyCode::KeyW) {
            m += fwd;
        }
        if input.is_down(KeyCode::KeyS) {
            m -= fwd;
        }
        if input.is_down(KeyCode::KeyD) {
            m += right;
        }
        if input.is_down(KeyCode::KeyA) {
            m -= right;
        }
        if input.is_down(KeyCode::Space) {
            m += Vec3::Y;
        }
        if input.is_down(KeyCode::ShiftLeft) {
            m -= Vec3::Y;
        }
        if m.length_squared() > 0.0 {
            self.cam.pos += m.normalize() * MOVE_SPEED * delta;
        }

        self.angle += delta * 0.5;
        self.fps_timer += delta;
        if self.fps_timer >= 1.0 {
            enex_core::info!("FPS: {:.0}", self.frames as f32 / self.fps_timer);
            self.fps_timer = 0.0;
            self.frames = 0;
        }
        self.frames += 1;
        false
    }

    fn render(&mut self) {
        if self.ctx.is_none() {
            return;
        }
        let need = self
            .swapchain
            .as_ref()
            .map_or(false, |sc| sc.needs_recreate);
        if self.resized || need {
            self.recreate_swapchain();
            self.resized = false;
        }

        let Some(ctx) = self.ctx.as_ref() else { return };
        let Some(sc) = self.swapchain.as_mut() else {
            return;
        };
        let Some(pipe) = self.pipeline.as_ref() else {
            return;
        };
        let Some(vb) = self.vertex_buffer.as_ref() else {
            return;
        };
        let Some(ib) = self.index_buffer.as_ref() else {
            return;
        };
        let Some(depth) = self.depth.as_ref() else {
            return;
        };
        if self.size.0 == 0 || self.size.1 == 0 {
            return;
        }

        match sc.begin_frame(ctx) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                enex_core::error!("begin_frame: {e}");
                return;
            }
        }

        let cmd = sc.cmd();
        let image = sc.images[sc.image_index as usize];
        let view = sc.views[sc.image_index as usize];
        let extent = sc.extent;
        let frame = sc.frame_index();
        let depth_img = depth.image;
        let depth_view = depth.view;

        let aspect = extent.width as f32 / extent.height.max(1) as f32;
        let model = Mat4::from_rotation_y(self.angle);
        let mut proj = Mat4::perspective_rh(60f32.to_radians(), aspect, 0.1, 100.0);
        proj.y_axis.y *= -1.0;
        let uniform = CameraUniform {
            mvp: (proj * self.cam.view() * model).to_cols_array_2d(),
        };
        let tex_idx = if self.use_second_texture { 1i32 } else { 0i32 };
        if let Err(e) = self.uniform_buffers[frame].write(bytes_of(&[uniform])) {
            enex_core::error!("UBO: {e}");
        }

        unsafe {
            let to_color = vk_barrier(
                image,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::ImageAspectFlags::COLOR,
            );
            let to_depth = vk_barrier(
                depth_img,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE
                    | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ,
                vk::ImageAspectFlags::DEPTH,
            );
            ctx.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                    | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_color, to_depth],
            );

            let color_clear = vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: self.clear_color,
                },
            };
            let depth_clear = vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 1.0,
                    stencil: 0,
                },
            };
            let color_att = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(color_clear);
            let depth_att = vk::RenderingAttachmentInfo::default()
                .image_view(depth_view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::DONT_CARE)
                .clear_value(depth_clear);
            let area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            let rendering = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(std::slice::from_ref(&color_att))
                .depth_attachment(&depth_att);
            ctx.device.cmd_begin_rendering(cmd, &rendering);

            let vp = vk::Viewport {
                x: 0.0,
                y: 0.0,
                width: extent.width as f32,
                height: extent.height as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            };
            ctx.device.cmd_set_viewport(cmd, 0, &[vp]);
            ctx.device.cmd_set_scissor(cmd, 0, &[area]);

            ctx.device
                .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipe.pipeline);
            ctx.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipe.layout,
                0,
                &[self.descriptor_sets[frame]],
                &[],
            );
            ctx.device
                .cmd_bind_vertex_buffers(cmd, 0, &[vb.handle], &[0]);
            ctx.device
                .cmd_bind_index_buffer(cmd, ib.handle, 0, vk::IndexType::UINT32);
            // Передаём индекс текстуры через push-константы (упрощение; в реальном движке — через vertex buffer)
            ctx.device.cmd_push_constants(
                cmd,
                pipe.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                &tex_idx.to_ne_bytes(),
            );
            ctx.device
                .cmd_draw_indexed(cmd, self.index_count, 1, 0, 0, 0);
            ctx.device.cmd_end_rendering(cmd);

            let to_present = vk_barrier(
                image,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::PRESENT_SRC_KHR,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::empty(),
                vk::ImageAspectFlags::COLOR,
            );
            ctx.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_present],
            );
        }
        if let Err(e) = sc.end_frame(ctx) {
            enex_core::error!("end_frame: {e}");
        }
    }

    fn on_resize(&mut self, w: u32, h: u32) {
        self.size = (w, h);
        self.resized = true;
    }

    fn shutdown(&mut self) {
        if let Some(ctx) = self.ctx.as_ref() {
            ctx.wait_idle();
        }
        if let (Some(ctx), Some(alloc)) = (self.ctx.as_ref(), self.allocator.as_mut()) {
            if let Some(vb) = self.vertex_buffer.as_mut() {
                vb.destroy(ctx, alloc);
            }
            if let Some(ib) = self.index_buffer.as_mut() {
                ib.destroy(ctx, alloc);
            }
            for ub in &mut self.uniform_buffers {
                ub.destroy(ctx, alloc);
            }
            if let Some(t) = self.texture.as_mut() {
                t.destroy(ctx, alloc);
            }
            if let Some(t) = self.texture2.as_mut() {
                t.destroy(ctx, alloc);
            }
            if let Some(d) = self.depth.as_mut() {
                d.destroy(ctx, alloc);
            }
        }
        self.vertex_buffer = None;
        self.index_buffer = None;
        self.uniform_buffers.clear();
        self.texture = None;
        self.depth = None;
        self.allocator = None;
        if let Some(ctx) = self.ctx.as_ref() {
            if let Some(pool) = self.descriptor_pool.as_ref() {
                pool.destroy(ctx);
            }
            if let Some(layout) = self.descriptor_layout.as_ref() {
                layout.destroy(ctx);
            }
            if let Some(p) = self.pipeline.as_ref() {
                p.destroy(ctx);
            }
        }
        if let (Some(sc), Some(ctx)) = (self.swapchain.as_mut(), self.ctx.as_ref()) {
            sc.destroy(ctx);
        }
        self.descriptor_sets.clear();
        self.descriptor_pool = None;
        self.descriptor_layout = None;
        self.pipeline = None;
        self.swapchain = None;
        self.ctx = None;
        enex_core::info!("Ресурсы освобождены");
    }
}

fn vk_barrier(
    image: vk::Image,
    old: vk::ImageLayout,
    new: vk::ImageLayout,
    src: vk::AccessFlags,
    dst: vk::AccessFlags,
    aspect: vk::ImageAspectFlags,
) -> vk::ImageMemoryBarrier<'static> {
    vk::ImageMemoryBarrier::default()
        .old_layout(old)
        .new_layout(new)
        .src_access_mask(src)
        .dst_access_mask(dst)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: aspect,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })
}

/// Собираем начальное состояние песочницы
fn make_sandbox() -> Sandbox {
    Sandbox {
        fps_timer: 0.0,
        frames: 0,
        angle: 0.0,
        cam: Camera {
            pos: Vec3::new(0.0, 0.0, 3.0),
            yaw: 0.0,
            pitch: 0.0,
        },
        ctx: None,
        allocator: None,
        swapchain: None,
        depth: None,
        pipeline: None,
        vertex_buffer: None,
        index_buffer: None,
        index_count: 0,
        texture: None,
        texture2: None,
        uniform_buffers: Vec::new(),
        descriptor_layout: None,
        descriptor_pool: None,
        descriptor_sets: Vec::new(),
        size: (1280, 720),
        resized: false,
        clear_color: [0.05, 0.07, 0.12, 1.0],
        use_second_texture: false,
        graph: None,
        plan: None,
    }
}

/// Точка входа для десктопа
pub fn run_sandbox() {
    enex_platform::run(make_sandbox(), WindowConfig::default());
}

/// Точка входа для Android (NativeActivity вызывает её сам)
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    enex_platform::run_android(make_sandbox(), WindowConfig::default(), app);
}
