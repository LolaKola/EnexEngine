//! Минимальный редактор Enex Engine на egui + Vulkan.
//! UI и игровой runtime разделены: редактор владеет исходной Scene.

use anyhow::{Context, Result};
use ash::vk;
use egui::{Context as EguiContext, DragValue, ViewportId};
use enex_core::glam::EulerRot;
use egui_ash_renderer::{DynamicRendering, Options as RendererOptions, RenderMode, Renderer};
use enex_scene::{Scene, SceneObject};
use enex_rhi_vk::{FRAMES_IN_FLIGHT, Swapchain, VkContext};
use egui_winit::State as EguiWinitState;
use std::collections::HashSet;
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

        // Передаём события egui: мышь, клавиатуру, текстовый ввод и масштабирование.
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

struct EditorRuntime {
    // Option позволяет явно уничтожить Vulkan-ресурсы в правильном порядке.
    context: Option<VkContext>,
    swapchain: Option<Swapchain>,
    renderer: Option<Renderer<egui_ash_renderer::allocator::DefaultAllocator>>,
    egui_context: EguiContext,
    egui_winit: EguiWinitState,
    scene: Scene,
    selected: Option<SceneObject>,
    resize_pending: bool,
    size: (u32, u32),
    textures_to_free: Vec<HashSet<egui::TextureId>>,
    is_shutdown: bool,
}

impl EditorRuntime {
    fn new(window: &Window) -> Result<Self> {
        // Создаём исходную сцену до GPU-ресурсов, чтобы ранняя ошибка не оставляла Vulkan handles.
        let mut scene = Scene::new("Main Scene");
        let _camera = scene.create_object("Camera")?;
        let cube = scene.create_object("Cube")?;
        scene.set_local_position(cube, enex_core::glam::Vec3::ZERO)?;

        let context = VkContext::new(
            window,
            window,
            "Enex Engine Editor",
            cfg!(debug_assertions),
        )
        .context("Не удалось создать Vulkan context")?;

        let size = window.inner_size();
        let swapchain = Swapchain::new(
            &context,
            size.width.max(1),
            size.height.max(1),
        )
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

        // egui рисуется в тот же Vulkan swapchain, отдельный GPU backend не создаётся.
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
                // Swapchain уничтожается до VkContext, так как использует его device.
                let mut swapchain = swapchain;
                swapchain.destroy(&context);
                return Err(error).context("Не удалось создать egui Vulkan renderer");
            }
        };

        let mut textures_to_free = Vec::with_capacity(FRAMES_IN_FLIGHT);
        for _ in 0..FRAMES_IN_FLIGHT {
            textures_to_free.push(HashSet::new());
        }

        Ok(Self {
            context: Some(context),
            swapchain: Some(swapchain),
            renderer: Some(renderer),
            egui_context,
            egui_winit,
            scene,
            selected: Some(cube),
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

        let context = self.context.as_ref().context("Vulkan context отсутствует")?;

        if self.resize_pending
            || self.swapchain.as_ref().is_some_and(|swapchain| swapchain.needs_recreate)
        {
            context.wait_idle();
            let swapchain = self.swapchain.as_mut().context("Swapchain отсутствует")?;
            swapchain.recreate(context, self.size.0, self.size.1)?;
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
        let output = egui_context.run(raw_input, |ctx| self.draw_ui(ctx));
        self.egui_winit
            .handle_platform_output(window, output.platform_output);

        let renderer = self.renderer.as_mut().context("Egui renderer отсутствует")?;
        for (texture_id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                renderer
                    .set_texture(
                        context.queue,
                        context.transfer_pool,
                        *texture_id,
                        delta,
                    )
                    .context("Не удалось обновить текстуру egui")?;
            }
        }

        let primitives = egui_context.tessellate(output.shapes, output.pixels_per_point);

        let swapchain = self.swapchain.as_mut().context("Swapchain отсутствует")?;
        if !swapchain.begin_frame(context)? {
            window.request_redraw();
            return Ok(());
        }

        let frame_index = swapchain.frame_index();
        // Освобождаем текстуры только после fence завершившегося кадра этого слота.
        for texture_id in self.textures_to_free[frame_index].drain() {
            renderer
                .free_texture(texture_id)
                .context("Не удалось освободить текстуру egui")?;
        }

        let command_buffer = swapchain.cmd();
        let image = swapchain.images[swapchain.image_index as usize];
        let image_view = swapchain.views[swapchain.image_index as usize];
        let extent = swapchain.extent;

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
            let area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent,
            };
            let rendering = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(std::slice::from_ref(&attachment));

            context.device.cmd_begin_rendering(command_buffer, &rendering);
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
        self.textures_to_free[frame_index].extend(output.textures_delta.free.iter().copied());

        Ok(())
    }

    fn draw_ui(&mut self, ctx: &EguiContext) {
        egui::TopBottomPanel::top("editor_toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ENEX");
                ui.separator();
                ui.label("File");
                ui.label("Edit");
                ui.label("Window");
                ui.separator();
                ui.label("Scene: Main Scene");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("● EDIT MODE");
                });
            });
        });

        egui::SidePanel::left("hierarchy_panel")
            .default_width(260.0)
            .min_width(190.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Hierarchy");
                    if ui.button("+").on_hover_text("Создать объект").clicked() {
                        if let Ok(object) = self.scene.create_object("GameObject") {
                            self.selected = Some(object);
                        }
                    }
                });
                ui.separator();
                let roots = self.scene.root_objects();
                for object in roots {
                    self.draw_hierarchy_item(ui, object, 0);
                }
            });

        egui::SidePanel::right("inspector_panel")
            .default_width(320.0)
            .min_width(240.0)
            .show(ctx, |ui| {
                ui.heading("Inspector");
                ui.separator();

                let Some(object) = self.selected.filter(|object| self.scene.contains(*object)) else {
                    ui.label("Выберите объект в Hierarchy");
                    return;
                };

                let mut name = self.scene.object_name(object).unwrap_or("GameObject").to_owned();
                if ui.text_edit_singleline(&mut name).changed() {
                    if let Err(error) = self.scene.rename_object(object, name) {
                        enex_core::error!("Не удалось переименовать объект: {error:#}");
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
                        let (mut x, mut y, mut z) = transform.rotation.to_euler(EulerRot::XYZ);
                        let mut rotation = [x.to_degrees(), y.to_degrees(), z.to_degrees()];
                        let rotation_changed = vector3_array_control(ui, &mut rotation);
                        if rotation_changed {
                            x = rotation[0].to_radians();
                            y = rotation[1].to_radians();
                            z = rotation[2].to_radians();
                            transform.rotation = enex_core::glam::Quat::from_euler(EulerRot::XYZ, x, y, z);
                            changed = true;
                        }

                        ui.add_space(4.0);
                        ui.label("Scale");
                        changed |= vector3_control(ui, &mut transform.scale);
                    });

                    if changed {
                        if let Err(error) = self.scene.set_local_transform(object, transform) {
                            enex_core::error!("Некорректный Transform: {error:#}");
                        }
                    }
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(18.0);
                ui.heading("Scene Viewport");
                ui.label("Vulkan Viewport будет подключён следующим шагом.");
                ui.add_space(12.0);
                ui.label("Сейчас здесь рабочая область редактора.");
            });
        });

        egui::TopBottomPanel::bottom("editor_status")
            .exact_height(24.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Objects: {}", self.scene.object_count()));
                    ui.separator();
                    ui.label(format!("Scene format: v{}", enex_scene::SCENE_FORMAT_VERSION));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label("Enex Engine 0.1.0");
                    });
                });
            });
    }

    fn draw_hierarchy_item(&mut self, ui: &mut egui::Ui, object: SceneObject, depth: usize) {
        let name = self.scene.object_name(object).unwrap_or("GameObject").to_owned();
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

    fn shutdown(&mut self) {
        if self.is_shutdown {
            return;
        }
        self.is_shutdown = true;

        if let Some(context) = self.context.as_ref() {
            context.wait_idle();
        }

        // Renderer освобождает pipeline, descriptor pool, textures и GPU buffers.
        self.renderer.take();

        if let (Some(swapchain), Some(context)) =
            (self.swapchain.as_mut(), self.context.as_ref())
        {
            swapchain.destroy(context);
        }
        self.swapchain.take();

        // VkContext уничтожается последним: после swapchain и UI renderer.
        self.context.take();
    }
}

fn vector3_control(ui: &mut egui::Ui, value: &mut enex_core::glam::Vec3) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.add(DragValue::new(&mut value.x).speed(0.1).prefix("X ")).changed();
        changed |= ui.add(DragValue::new(&mut value.y).speed(0.1).prefix("Y ")).changed();
        changed |= ui.add(DragValue::new(&mut value.z).speed(0.1).prefix("Z ")).changed();
    });
    changed
}

fn vector3_array_control(ui: &mut egui::Ui, value: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.add(DragValue::new(&mut value[0]).speed(0.5).prefix("X ")).changed();
        changed |= ui.add(DragValue::new(&mut value[1]).speed(0.5).prefix("Y ")).changed();
        changed |= ui.add(DragValue::new(&mut value[2]).speed(0.5).prefix("Z ")).changed();
    });
    changed
}
