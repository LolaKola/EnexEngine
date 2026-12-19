//! Редактор Enex Engine: egui-интерфейс и Vulkan presentation.
//! Исходная Scene принадлежит редактору; игровой runtime создаётся отдельно.

use anyhow::{Context, Result};
use ash::vk;
use egui::{Context as EguiContext, DragValue, ViewportId};
use egui_ash_renderer::{DynamicRendering, Options as RendererOptions, RenderMode, Renderer};
use egui_winit::State as EguiWinitState;
use enex_core::glam::{EulerRot, Mat4, Vec3, Vec4};
use enex_rhi_vk::{
    Allocator, Buffer, DepthBuffer, FRAMES_IN_FLIGHT, GraphicsPipeline, GraphicsPipelineDesc,
    Swapchain, VkContext, create_allocator, upload_buffer,
};
use enex_scene::{Scene, SceneObject};
use std::{collections::HashSet, fs, mem::size_of_val, path::PathBuf, slice};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// Запускает отдельное окно редактора.
pub fn run() -> Result<()> {
    enex_core::init();
    let event_loop = EventLoop::new().context("Не удалось создать EventLoop")?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut application = EditorApplication::default();
    event_loop
        .run_app(&mut application)
        .context("Ошибка event loop редактора")?;

    Ok(())
}

#[derive(Default)]
struct EditorApplication {
    window: Option<Window>,
    runtime: Option<EditorRuntime>,
}

impl ApplicationHandler for EditorApplication {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = Window::default_attributes()
            .with_title("Enex Engine Editor")
            .with_inner_size(PhysicalSize::new(1440, 900))
            .with_min_inner_size(PhysicalSize::new(960, 640));

        let window = match event_loop.create_window(attributes) {
            Ok(window) => window,
            Err(error) => {
                enex_core::error!("Не удалось создать окно редактора: {error}");
                event_loop.exit();
                return;
            }
        };

        match EditorRuntime::new(&window) {
            Ok(runtime) => {
                self.runtime = Some(runtime);
                window.request_redraw();
                self.window = Some(window);
                enex_core::info!("Enex Editor запущен");
            }
            Err(error) => {
                enex_core::error!("Не удалось инициализировать редактор: {error:#}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };

        let response = runtime.egui_winit.on_window_event(window, &event);
        if response.repaint {
            window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => {
                runtime.shutdown();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                runtime.resize(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = runtime.render(window) {
                    enex_core::error!("Ошибка кадра редактора: {error:#}");
                    runtime.shutdown();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.shutdown();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewportTool {
    Select,
    Move,
    Rotate,
    Scale,
}

impl ViewportTool {
    fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Move => "Move",
            Self::Rotate => "Rotate",
            Self::Scale => "Scale",
        }
    }
}

struct ViewportCamera {
    yaw: f32,
    pitch: f32,
    distance: f32,
    target: Vec3,
}

impl Default for ViewportCamera {
    fn default() -> Self {
        Self {
            yaw: -0.75,
            pitch: 0.35,
            distance: 6.0,
            target: Vec3::ZERO,
        }
    }
}

struct EditorRuntime {
    // GPU-ресурсы уничтожаются вручную в обратном порядке создания.
    context: Option<VkContext>,
    swapchain: Option<Swapchain>,
    renderer: Option<Renderer<egui_ash_renderer::allocator::DefaultAllocator>>,
    // GPU-ресурсы 3D-сцены уничтожаются до allocator и Vulkan device.
    allocator: Option<Allocator>,
    mesh_vertex_buffer: Option<Buffer>,
    mesh_index_buffer: Option<Buffer>,
    mesh_index_count: u32,
    mesh_pipeline: Option<GraphicsPipeline>,
    depth_buffers: Vec<DepthBuffer>,
    viewport_rect: Option<egui::Rect>,
    egui_context: EguiContext,
    egui_winit: EguiWinitState,
    scene: Scene,
    selected: Option<SceneObject>,
    viewport_camera: ViewportCamera,
    viewport_tool: ViewportTool,
    save_path: String,
    status_message: String,
    resize_pending: bool,
    size: (u32, u32),
    textures_to_free: Vec<HashSet<egui::TextureId>>,
    is_shutdown: bool,
}

impl EditorRuntime {
    fn new(window: &Window) -> Result<Self> {
        // Создаём сцену до GPU-ресурсов, чтобы ранняя ошибка не оставляла Vulkan handles.
        let mut scene = Scene::new("Main Scene");
        let _camera = scene.create_object("Camera")?;
        let cube = scene.create_object("Cube")?;
        scene.set_local_position(cube, Vec3::ZERO)?;

        let context = VkContext::new(window, window, "Enex Engine Editor", cfg!(debug_assertions))
            .context("Не удалось создать Vulkan context")?;

        let size = window.inner_size();
        let swapchain = Swapchain::new(&context, size.width.max(1), size.height.max(1))
            .context("Не удалось создать swapchain редактора")?;

        let egui_context = EguiContext::default();
        egui_context.set_visuals(egui::Visuals::dark());

        let egui_winit = EguiWinitState::new(
            egui_context.clone(),
            ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        // egui использует тот же Vulkan device и swapchain, отдельный backend не создаётся.
        let renderer = match Renderer::with_default_allocator(
            &context.instance,
            context.physical_device,
            context.device.clone(),
            RenderMode::DynamicRendering(DynamicRendering {
                color_attachment_format: swapchain.format,
                depth_attachment_format: None,
                stencil_attachment_format: None,
            }),
            RendererOptions {
                in_flight_frames: FRAMES_IN_FLIGHT,
                srgb_framebuffer: swapchain.format == vk::Format::B8G8R8A8_SRGB
                    || swapchain.format == vk::Format::R8G8B8A8_SRGB,
                ..Default::default()
            },
        ) {
            Ok(renderer) => renderer,
            Err(error) => {
                let mut swapchain = swapchain;
                swapchain.destroy(&context);
                return Err(error).context("Не удалось создать egui Vulkan renderer");
            }
        };

        // Создаём GPU allocator, индексированную геометрию куба и depth targets.
        let mut allocator = create_allocator(&context)?;
        let vertices = cube_mesh_vertices();
        let indices = cube_mesh_indices();
        let vertex_buffer = upload_buffer(
            &context,
            &mut allocator,
            "editor cube vertices",
            bytes_of_slice(&vertices),
            vk::BufferUsageFlags::VERTEX_BUFFER,
        )?;
        let index_buffer = upload_buffer(
            &context,
            &mut allocator,
            "editor cube indices",
            bytes_of_slice(&indices),
            vk::BufferUsageFlags::INDEX_BUFFER,
        )?;
        let mesh_pipeline = create_mesh_pipeline(&context, swapchain.format)?;
        let mut depth_buffers = Vec::with_capacity(swapchain.images.len());
        for _ in &swapchain.images {
            depth_buffers.push(DepthBuffer::new(
                &context,
                &mut allocator,
                swapchain.extent.width,
                swapchain.extent.height,
            )?);
        }

        let textures_to_free = (0..FRAMES_IN_FLIGHT).map(|_| HashSet::new()).collect();

        Ok(Self {
            context: Some(context),
            swapchain: Some(swapchain),
            renderer: Some(renderer),
            allocator: Some(allocator),
            mesh_vertex_buffer: Some(vertex_buffer),
            mesh_index_buffer: Some(index_buffer),
            mesh_index_count: indices.len() as u32,
            mesh_pipeline: Some(mesh_pipeline),
            depth_buffers,
            viewport_rect: None,
            egui_context,
            egui_winit,
            scene,
            selected: Some(cube),
            viewport_camera: ViewportCamera::default(),
            viewport_tool: ViewportTool::Select,
            save_path: "assets/scenes/main_scene.ron".to_owned(),
            status_message: "Готово".to_owned(),
            resize_pending: false,
            size: (size.width.max(1), size.height.max(1)),
            textures_to_free,
            is_shutdown: false,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.resize_pending = true;
    }

    fn render(&mut self, window: &Window) -> Result<()> {
        if self.is_shutdown || self.size.0 == 0 || self.size.1 == 0 {
            return Ok(());
        }

        // Ограничиваем заимствование Vulkan context областью resize.
        // Иначе неизменяемая ссылка на поле context конфликтует с &mut self в UI closure.
        if self.resize_pending
            || self
                .swapchain
                .as_ref()
                .is_some_and(|swapchain| swapchain.needs_recreate)
        {
            let context = self
                .context
                .as_ref()
                .context("Vulkan context отсутствует")?;
            context.wait_idle();
            let swapchain = self.swapchain.as_mut().context("Swapchain отсутствует")?;
            let old_format = swapchain.format;
            swapchain.recreate(context, self.size.0, self.size.1)?;

            // После ожидания GPU пересоздаём depth images под новый размер swapchain.
            let allocator = self
                .allocator
                .as_mut()
                .context("GPU allocator отсутствует")?;
            for depth in &mut self.depth_buffers {
                depth.destroy(context, allocator);
            }
            self.depth_buffers.clear();
            for _ in &swapchain.images {
                self.depth_buffers.push(DepthBuffer::new(
                    context,
                    allocator,
                    swapchain.extent.width,
                    swapchain.extent.height,
                )?);
            }

            // Новый формат swapchain требует нового graphics pipeline.
            if old_format != swapchain.format {
                if let Some(pipeline) = self.mesh_pipeline.take() {
                    pipeline.destroy(context);
                }
                self.mesh_pipeline = Some(create_mesh_pipeline(context, swapchain.format)?);
            }

            self.renderer
                .as_mut()
                .context("Egui renderer отсутствует")?
                .set_render_mode(RenderMode::DynamicRendering(DynamicRendering {
                    color_attachment_format: swapchain.format,
                    depth_attachment_format: None,
                    stencil_attachment_format: None,
                }))
                .context("Не удалось обновить pipeline egui после resize")?;
            self.resize_pending = false;
        }

        let raw_input = self.egui_winit.take_egui_input(window);
        let egui_context = self.egui_context.clone();
        // UI closure получает эксклюзивный доступ к EditorRuntime без активного borrow context.
        let mut output = egui_context.run_ui(raw_input, |ui| self.draw_ui(ui));
        self.egui_winit
            .handle_platform_output(window, output.platform_output);

        // После построения UI повторно берём Vulkan context для записи команд кадра.
        let context = self
            .context
            .as_ref()
            .context("Vulkan context отсутствует")?;
        let renderer = self
            .renderer
            .as_mut()
            .context("Egui renderer отсутствует")?;
        // Сохраняем список удаления отдельно: TexturesDelta в egui 0.36
        // проверяет в Drop, что интеграция явно обработала все накопленные изменения.
        let textures_to_free = output.textures_delta.free.clone();
        let texture_update_result = (|| -> Result<()> {
            for (texture_id, deltas) in &output.textures_delta.set {
                for delta in deltas {
                    renderer
                        .set_texture(context.queue, context.transfer_pool, *texture_id, delta)
                        .context("Не удалось обновить текстуру egui")?;
                }
            }
            Ok(())
        })();

        // Отмечаем set/free delta обработанными даже при ошибке Vulkan upload,
        // чтобы Drop не заменил исходную ошибку дополнительным panic.
        output.textures_delta.clear();
        texture_update_result?;

        let primitives = egui_context.tessellate(output.shapes, output.pixels_per_point);
        let mut model_matrices = Vec::new();
        for object in self.scene.root_objects() {
            collect_mesh_models(&self.scene, object, &mut model_matrices);
        }
        let viewport_rect = self.viewport_rect.unwrap_or_else(|| {
            egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size.0 as f32, self.size.1 as f32),
            )
        });
        let swapchain = self.swapchain.as_mut().context("Swapchain отсутствует")?;
        if !swapchain.begin_frame(context)? {
            window.request_redraw();
            return Ok(());
        }

        let frame_index = swapchain.frame_index();
        // Освобождаем текстуры только после завершения fence соответствующего кадра.
        for texture_id in self.textures_to_free[frame_index].drain() {
            renderer
                .free_texture(texture_id)
                .context("Не удалось освободить текстуру egui")?;
        }

        let command_buffer = swapchain.cmd();
        let image = swapchain.images[swapchain.image_index as usize];
        let image_view = swapchain.views[swapchain.image_index as usize];
        let extent = swapchain.extent;
        let depth = &self.depth_buffers[swapchain.image_index as usize];
        let mesh_pipeline = self
            .mesh_pipeline
            .as_ref()
            .context("Mesh pipeline отсутствует")?;
        let vertex_buffer = self
            .mesh_vertex_buffer
            .as_ref()
            .context("Vertex buffer отсутствует")?;
        let index_buffer = self
            .mesh_index_buffer
            .as_ref()
            .context("Index buffer отсутствует")?;

        // Переводим координаты Scene Viewport из логических points в физические пиксели.
        let ppp = output.pixels_per_point;
        let mut sx = (viewport_rect.min.x * ppp).floor().max(0.0) as u32;
        let mut sy = (viewport_rect.min.y * ppp).floor().max(0.0) as u32;
        sx = sx.min(extent.width.saturating_sub(1));
        sy = sy.min(extent.height.saturating_sub(1));
        let sw = ((viewport_rect.width() * ppp).ceil().max(1.0) as u32)
            .min(extent.width.saturating_sub(sx))
            .max(1);
        let sh = ((viewport_rect.height() * ppp).ceil().max(1.0) as u32)
            .min(extent.height.saturating_sub(sy))
            .max(1);

        // Для Vulkan инвертируем Y в projection, UI-проекция остаётся неизменной.
        let aspect = (viewport_rect.width() / viewport_rect.height().max(1.0)).max(0.1);
        let camera_direction = Vec3::new(
            self.viewport_camera.yaw.cos() * self.viewport_camera.pitch.cos(),
            self.viewport_camera.pitch.sin(),
            self.viewport_camera.yaw.sin() * self.viewport_camera.pitch.cos(),
        );
        let camera_position =
            self.viewport_camera.target + camera_direction * self.viewport_camera.distance;
        let view = Mat4::look_at_rh(camera_position, self.viewport_camera.target, Vec3::Y);
        let mut projection = Mat4::perspective_rh(45.0_f32.to_radians(), aspect, 0.05, 500.0);
        projection.y_axis.y *= -1.0;
        let view_projection = projection * view;

        unsafe {
            let to_color = vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });

            context.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_color],
            );

            // Depth image принадлежит конкретной картинке swapchain и не конфликтует
            // с другим кадром, который может находиться в полёте.
            let to_depth = vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(
                    vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                        | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                )
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(depth.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::DEPTH,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });
            context.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_depth],
            );

            let clear = vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0.055, 0.063, 0.078, 1.0],
                },
            };
            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(image_view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(clear);
            let depth_attachment = vk::RenderingAttachmentInfo::default()
                .image_view(depth.view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::DONT_CARE)
                .clear_value(vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: 1.0,
                        stencil: 0,
                    },
                });
            let area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            let rendering = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(std::slice::from_ref(&attachment))
                .depth_attachment(&depth_attachment);

            context
                .device
                .cmd_begin_rendering(command_buffer, &rendering);

            let viewport = vk::Viewport::default()
                .x(sx as f32)
                .y(sy as f32)
                .width(sw as f32)
                .height(sh as f32)
                .min_depth(0.0)
                .max_depth(1.0);
            let scissor = vk::Rect2D {
                offset: vk::Offset2D {
                    x: sx as i32,
                    y: sy as i32,
                },
                extent: vk::Extent2D {
                    width: sw,
                    height: sh,
                },
            };
            context
                .device
                .cmd_set_viewport(command_buffer, 0, &[viewport]);
            context
                .device
                .cmd_set_scissor(command_buffer, 0, &[scissor]);
            context.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                mesh_pipeline.pipeline,
            );
            context.device.cmd_bind_vertex_buffers(
                command_buffer,
                0,
                &[vertex_buffer.handle],
                &[0],
            );
            context.device.cmd_bind_index_buffer(
                command_buffer,
                index_buffer.handle,
                0,
                vk::IndexType::UINT32,
            );

            // Каждый объект получает собственную MVP-матрицу через push constants.
            for model in &model_matrices {
                let mvp = (view_projection * *model).to_cols_array();
                let mvp_bytes = slice::from_raw_parts(mvp.as_ptr().cast::<u8>(), size_of_val(&mvp));
                context.device.cmd_push_constants(
                    command_buffer,
                    mesh_pipeline.layout,
                    vk::ShaderStageFlags::VERTEX,
                    0,
                    mvp_bytes,
                );
                context
                    .device
                    .cmd_draw_indexed(command_buffer, self.mesh_index_count, 1, 0, 0, 0);
            }

            // UI рисуется после 3D и остаётся верхним слоем редактора.
            renderer
                .cmd_draw(command_buffer, extent, output.pixels_per_point, &primitives)
                .context("Не удалось записать UI-команды egui")?;
            context.device.cmd_end_rendering(command_buffer);

            let to_present = vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                .dst_access_mask(vk::AccessFlags::empty())
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });

            context.device.cmd_pipeline_barrier(
                command_buffer,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_present],
            );
        }

        swapchain.end_frame(context)?;
        self.textures_to_free[frame_index].extend(textures_to_free);
        Ok(())
    }

    fn draw_ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("editor_toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ENEX");
                ui.separator();
                ui.label("File");
                ui.label("Edit");
                ui.label("Window");
                ui.separator();
                ui.label(format!("Scene: {}", self.scene.name()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("● EDIT MODE");
                });
            });
        });

        egui::Panel::bottom("editor_status")
            .exact_size(26.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Objects: {}", self.scene.object_count()));
                    ui.separator();
                    ui.label(format!(
                        "Scene format: v{}",
                        enex_scene::SCENE_FORMAT_VERSION
                    ));
                    ui.separator();
                    ui.label(&self.status_message);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label("Enex Engine 0.1.0");
                    });
                });
            });

        egui::Panel::left("hierarchy_panel")
            .default_size(250.0)
            .min_size(190.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Hierarchy");
                    if ui.button("+").on_hover_text("Создать объект").clicked() {
                        match self.scene.create_object("GameObject") {
                            Ok(object) => {
                                self.selected = Some(object);
                                self.status_message = "Создан GameObject".to_owned();
                            }
                            Err(error) => {
                                self.status_message = format!("Ошибка создания: {error:#}");
                            }
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let roots = self.scene.root_objects();
                    for object in roots {
                        self.draw_hierarchy_item(ui, object, 0);
                    }
                });
            });

        egui::Panel::right("inspector_panel")
            .default_size(320.0)
            .min_size(240.0)
            .resizable(true)
            .show(ui, |ui| {
                self.draw_inspector(ui);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            self.draw_viewport_toolbar(ui);
            ui.separator();
            self.draw_viewport(ui);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Scene file:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.save_path)
                        .desired_width(260.0)
                        .hint_text("assets/scenes/main_scene.ron"),
                );
                if ui.button("Save Scene").clicked() {
                    self.save_scene();
                }
            });
        });
    }

    fn draw_inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        ui.separator();

        let Some(object) = self.selected.filter(|object| self.scene.contains(*object)) else {
            ui.label("Выберите объект в Hierarchy");
            return;
        };

        let mut name = self
            .scene
            .object_name(object)
            .unwrap_or("GameObject")
            .to_owned();
        if ui.text_edit_singleline(&mut name).changed() {
            if let Err(error) = self.scene.rename_object(object, name) {
                self.status_message = format!("Ошибка имени: {error:#}");
            }
        }

        ui.separator();
        if let Some(current) = self.scene.local_transform(object).copied() {
            let mut transform = current;
            let mut changed = false;

            ui.collapsing("Transform", |ui| {
                ui.label("Position");
                changed |= vector3_control(ui, &mut transform.position);
                ui.add_space(4.0);

                ui.label("Rotation (degrees)");
                let (x, y, z) = transform.rotation.to_euler(EulerRot::XYZ);
                let mut rotation = [x.to_degrees(), y.to_degrees(), z.to_degrees()];
                if vector3_array_control(ui, &mut rotation) {
                    transform.rotation = enex_core::glam::Quat::from_euler(
                        EulerRot::XYZ,
                        rotation[0].to_radians(),
                        rotation[1].to_radians(),
                        rotation[2].to_radians(),
                    );
                    changed = true;
                }

                ui.add_space(4.0);
                ui.label("Scale");
                changed |= vector3_control(ui, &mut transform.scale);
            });

            if changed {
                if let Err(error) = self.scene.set_local_transform(object, transform) {
                    self.status_message = format!("Некорректный Transform: {error:#}");
                }
            }
        }
    }

    fn draw_viewport_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Scene Viewport");
            ui.separator();
            for tool in [
                ViewportTool::Select,
                ViewportTool::Move,
                ViewportTool::Rotate,
                ViewportTool::Scale,
            ] {
                let selected = self.viewport_tool == tool;
                if ui.selectable_label(selected, tool.label()).clicked() {
                    self.viewport_tool = tool;
                }
            }
            ui.separator();
            if ui.button("Frame Selected").clicked() {
                if let Some(object) = self.selected {
                    if let Ok(matrix) = self.scene.world_matrix(object) {
                        self.viewport_camera.target = matrix.transform_point3(Vec3::ZERO);
                    }
                }
            }
        });
    }

    fn draw_viewport(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size().max(egui::vec2(100.0, 100.0));
        let (rect, response) = ui.allocate_exact_size(available, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        self.viewport_rect = Some(rect);

        let aspect = (rect.width() / rect.height()).max(0.1);
        let camera_direction = Vec3::new(
            self.viewport_camera.yaw.cos() * self.viewport_camera.pitch.cos(),
            self.viewport_camera.pitch.sin(),
            self.viewport_camera.yaw.sin() * self.viewport_camera.pitch.cos(),
        );
        let camera_position =
            self.viewport_camera.target + camera_direction * self.viewport_camera.distance;
        let view = Mat4::look_at_rh(camera_position, self.viewport_camera.target, Vec3::Y);
        let projection = Mat4::perspective_rh(45.0_f32.to_radians(), aspect, 0.05, 500.0);
        let view_projection = projection * view;

        // Сетка и мировые оси помогают ориентироваться в пространстве.
        for coordinate in -10..=10 {
            let value = coordinate as f32;
            let color = if coordinate == 0 {
                egui::Color32::from_gray(95)
            } else {
                egui::Color32::from_gray(52)
            };
            if let (Some(a), Some(b)) = (
                project_point(view_projection, Vec3::new(value, 0.0, -10.0), rect),
                project_point(view_projection, Vec3::new(value, 0.0, 10.0), rect),
            ) {
                painter.line_segment([a, b], egui::Stroke::new(1.0, color));
            }
            if let (Some(a), Some(b)) = (
                project_point(view_projection, Vec3::new(-10.0, 0.0, value), rect),
                project_point(view_projection, Vec3::new(10.0, 0.0, value), rect),
            ) {
                painter.line_segment([a, b], egui::Stroke::new(1.0, color));
            }
        }

        if let Some(object) = self.selected.filter(|object| self.scene.contains(*object)) {
            if let Ok(world) = self.scene.world_matrix(object) {
                let origin = world.transform_point3(Vec3::ZERO);
                self.paint_gizmo(&painter, view_projection, rect, origin);
            }
        }

        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll.abs() > 0.0 {
                self.viewport_camera.distance =
                    (self.viewport_camera.distance * (-scroll * 0.001).exp()).clamp(1.0, 80.0);
            }
        }

        if response.dragged() {
            let delta = ui.input(|input| input.pointer.delta());
            match self.viewport_tool {
                ViewportTool::Select => {
                    // Инвертируем вращение орбиты: камера следует за направлением перетаскивания.
                    // Движение мыши вправо/вверх вращает обзор в соответствующую сторону.
                    self.viewport_camera.yaw -= delta.x * 0.008;
                    self.viewport_camera.pitch =
                        (self.viewport_camera.pitch - delta.y * 0.008).clamp(-1.45, 1.45);
                }
                ViewportTool::Move | ViewportTool::Rotate | ViewportTool::Scale => {
                    self.apply_viewport_gizmo_delta(delta);
                }
            }
        }

        if response.double_clicked() {
            self.viewport_camera = ViewportCamera::default();
        }

        painter.text(
            rect.left_top() + egui::vec2(12.0, 10.0),
            egui::Align2::LEFT_TOP,
            "LMB drag: orbit / transform  |  Wheel: zoom  |  Double click: reset",
            egui::FontId::proportional(11.0),
            egui::Color32::from_gray(170),
        );
    }

    fn paint_gizmo(
        &self,
        painter: &egui::Painter,
        view_projection: Mat4,
        viewport: egui::Rect,
        origin: Vec3,
    ) {
        let Some(center) = project_point(view_projection, origin, viewport) else {
            return;
        };
        let axes = [
            (Vec3::X, egui::Color32::from_rgb(235, 80, 75)),
            (Vec3::Y, egui::Color32::from_rgb(105, 220, 125)),
            (Vec3::Z, egui::Color32::from_rgb(85, 155, 245)),
        ];
        for (axis, color) in axes {
            if let Some(end) = project_point(view_projection, origin + axis, viewport) {
                painter.line_segment([center, end], egui::Stroke::new(3.0, color));
                painter.circle_filled(end, 3.5, color);
            }
        }
    }

    fn apply_viewport_gizmo_delta(&mut self, delta: egui::Vec2) {
        let Some(object) = self.selected.filter(|object| self.scene.contains(*object)) else {
            return;
        };

        let tool = self.viewport_tool;
        let result = self.scene.update_transform(object, |transform| {
            match tool {
                ViewportTool::Select => {}
                ViewportTool::Move => {
                    // Перемещаем объект в экранной плоскости относительно ориентации камеры.
                    // Поэтому движение мыши вправо/вверх всегда двигает объект туда же на экране.
                    let camera_direction = Vec3::new(
                        self.viewport_camera.yaw.cos() * self.viewport_camera.pitch.cos(),
                        self.viewport_camera.pitch.sin(),
                        self.viewport_camera.yaw.sin() * self.viewport_camera.pitch.cos(),
                    );
                    let camera_forward = -camera_direction;
                    let camera_right = camera_forward.cross(Vec3::Y).normalize();
                    let camera_up = camera_right.cross(camera_forward).normalize();
                    transform.position += (camera_right * delta.x - camera_up * delta.y) * 0.01;
                }
                ViewportTool::Rotate => {
                    // Вращение следует за направлением перетаскивания мыши.
                    let rotation = enex_core::glam::Quat::from_rotation_y(-delta.x * 0.01)
                        * enex_core::glam::Quat::from_rotation_x(-delta.y * 0.01);
                    transform.rotation = (rotation * transform.rotation).normalize();
                }
                ViewportTool::Scale => {
                    let amount = delta.x * 0.01;
                    transform.scale =
                        (transform.scale + Vec3::splat(amount)).max(Vec3::splat(0.01));
                }
            }
            Ok(())
        });

        if let Err(error) = result {
            self.status_message = format!("Gizmo: {error:#}");
        }
    }

    fn draw_hierarchy_item(&mut self, ui: &mut egui::Ui, object: SceneObject, depth: usize) {
        let name = self
            .scene
            .object_name(object)
            .unwrap_or("GameObject")
            .to_owned();
        let selected = self.selected == Some(object);
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 14.0);
            if ui.selectable_label(selected, format!("◇ {name}")).clicked() {
                self.selected = Some(object);
            }
        });

        for child in self.scene.children(object) {
            self.draw_hierarchy_item(ui, child, depth + 1);
        }
    }

    fn save_scene(&mut self) {
        let path = PathBuf::from(self.save_path.trim());
        if path.as_os_str().is_empty() {
            self.status_message = "Укажите путь сохранения сцены".to_owned();
            return;
        }

        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            if let Err(error) = fs::create_dir_all(parent) {
                self.status_message = format!("Не удалось создать каталог: {error}");
                return;
            }
        }

        match self.scene.save_to_file(&path) {
            Ok(()) => {
                self.status_message = format!("Сцена сохранена: {}", path.display());
            }
            Err(error) => {
                self.status_message = format!("Ошибка сохранения: {error:#}");
            }
        }
    }

    fn shutdown(&mut self) {
        if self.is_shutdown {
            return;
        }
        self.is_shutdown = true;

        if let Some(context) = self.context.as_ref() {
            context.wait_idle();
        }

        // Сначала освобождаем pipeline и GPU allocations, пока allocator/device живы.
        if let (Some(context), Some(allocator)) = (self.context.as_ref(), self.allocator.as_mut()) {
            if let Some(pipeline) = self.mesh_pipeline.take() {
                pipeline.destroy(context);
            }
            if let Some(buffer) = self.mesh_vertex_buffer.as_mut() {
                buffer.destroy(context, allocator);
            }
            self.mesh_vertex_buffer.take();
            if let Some(buffer) = self.mesh_index_buffer.as_mut() {
                buffer.destroy(context, allocator);
            }
            self.mesh_index_buffer.take();
            for depth in &mut self.depth_buffers {
                depth.destroy(context, allocator);
            }
            self.depth_buffers.clear();
        }
        self.allocator.take();

        // Затем уничтожаем egui renderer, swapchain и Vulkan device.
        self.renderer.take();
        if let (Some(swapchain), Some(context)) = (self.swapchain.as_mut(), self.context.as_ref()) {
            swapchain.destroy(context);
        }
        self.swapchain.take();
        self.context.take();
    }
}

// Гарантируем освобождение GPU-ресурсов и при panic/раннем выходе из event loop.
impl Drop for EditorRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn project_point(view_projection: Mat4, point: Vec3, viewport: egui::Rect) -> Option<egui::Pos2> {
    let clip = view_projection * Vec4::new(point.x, point.y, point.z, 1.0);
    if clip.w <= 0.001 || !clip.is_finite() {
        return None;
    }

    let ndc = clip.truncate() / clip.w;
    if !ndc.is_finite() {
        return None;
    }

    Some(egui::pos2(
        viewport.center().x + ndc.x * viewport.width() * 0.5,
        viewport.center().y - ndc.y * viewport.height() * 0.5,
    ))
}

// Куб: позиция, цвет и UV — плотный vertex format из восьми float.
fn cube_mesh_vertices() -> [[f32; 8]; 8] {
    [
        [-0.5, -0.5, -0.5, 0.85, 0.25, 0.22, 0.0, 0.0],
        [0.5, -0.5, -0.5, 0.25, 0.80, 0.30, 1.0, 0.0],
        [0.5, 0.5, -0.5, 0.25, 0.45, 0.90, 1.0, 1.0],
        [-0.5, 0.5, -0.5, 0.90, 0.75, 0.20, 0.0, 1.0],
        [-0.5, -0.5, 0.5, 0.25, 0.75, 0.85, 0.0, 0.0],
        [0.5, -0.5, 0.5, 0.85, 0.35, 0.75, 1.0, 0.0],
        [0.5, 0.5, 0.5, 0.95, 0.55, 0.25, 1.0, 1.0],
        [-0.5, 0.5, 0.5, 0.35, 0.85, 0.45, 0.0, 1.0],
    ]
}

// Шесть граней куба разбиты на двенадцать треугольников.
fn cube_mesh_indices() -> [u32; 36] {
    [
        0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 3, 7, 6, 3, 6, 2, 0, 4, 7, 0, 7, 3,
        1, 2, 6, 1, 6, 5,
    ]
}

// Данные vertex/index состоят только из инициализированных f32/u32 без padding.
fn bytes_of_slice<T>(values: &[T]) -> &[u8] {
    unsafe { slice::from_raw_parts(values.as_ptr().cast::<u8>(), size_of_val(values)) }
}

// Собираем мировые матрицы всех renderable-объектов и пропускаем служебную камеру.
fn collect_mesh_models(scene: &Scene, object: SceneObject, output: &mut Vec<Mat4>) {
    if scene.object_name(object) != Some("Camera") {
        if let Ok(world) = scene.world_matrix(object) {
            output.push(world);
        }
    }
    for child in scene.children(object) {
        collect_mesh_models(scene, child, output);
    }
}

// Собираем pipeline под текущий формат swapchain и D32 depth attachment.
fn create_mesh_pipeline(ctx: &VkContext, color_format: vk::Format) -> Result<GraphicsPipeline> {
    let bindings = [vk::VertexInputBindingDescription::default()
        .binding(0)
        .stride((8 * std::mem::size_of::<f32>()) as u32)
        .input_rate(vk::VertexInputRate::VERTEX)];
    let attributes = [
        vk::VertexInputAttributeDescription::default()
            .location(0)
            .binding(0)
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(0),
        vk::VertexInputAttributeDescription::default()
            .location(1)
            .binding(0)
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(12),
        vk::VertexInputAttributeDescription::default()
            .location(2)
            .binding(0)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(24),
    ];
    // Преобразуем EnexError в anyhow::Error для единого API редактора.
    Ok(GraphicsPipeline::new(
        ctx,
        &GraphicsPipelineDesc {
            vert_spv: enex_shaders::get("mesh.vert").context("SPIR-V mesh.vert не найден")?,
            frag_spv: enex_shaders::get("mesh.frag").context("SPIR-V mesh.frag не найден")?,
            color_format,
            vertex_bindings: &bindings,
            vertex_attributes: &attributes,
            set_layouts: &[],
            depth_format: Some(vk::Format::D32_SFLOAT),
            depth_test: true,
        },
    )?)
}

fn vector3_control(ui: &mut egui::Ui, value: &mut Vec3) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .add(DragValue::new(&mut value.x).speed(0.1).prefix("X "))
            .changed();
        changed |= ui
            .add(DragValue::new(&mut value.y).speed(0.1).prefix("Y "))
            .changed();
        changed |= ui
            .add(DragValue::new(&mut value.z).speed(0.1).prefix("Z "))
            .changed();
    });
    changed
}

fn vector3_array_control(ui: &mut egui::Ui, value: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .add(DragValue::new(&mut value[0]).speed(0.5).prefix("X "))
            .changed();
        changed |= ui
            .add(DragValue::new(&mut value[1]).speed(0.5).prefix("Y "))
            .changed();
        changed |= ui
            .add(DragValue::new(&mut value[2]).speed(0.5).prefix("Z "))
            .changed();
    });
    changed
}
